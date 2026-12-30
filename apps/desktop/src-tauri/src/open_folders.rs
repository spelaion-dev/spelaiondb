//! The folders the window holds open (ADR-075, SDB-500): an ordered list, at most
//! [`MAX_FOLDERS`], each with its own configuration (that folder loaded alone with the personal
//! layer, `spelaion_config::load`). No configuration ever holds two repositories: which layers a
//! connection sees, and what a personal connection takes from the open folders, is the
//! configuration crate's (`Resolver::with_open_folders`, `Config::connection_definition_open`).
//!
//! The page still shows one folder at a time: the last one opened ([`OpenFolders::shown`]), and
//! choosing a folder closes the others first. The list, its limit, the same root never twice
//! and what is remembered between runs are decided here, with their tests, so the card that
//! shows several folders only changes the page.
//!
//! A folder whose disk does not answer ([`disk::WAIT`]) stays in the list, and is remembered, as
//! one that is not read: only [`back`] asks its disk, until it answers (SDB-836).

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use futures_util::future::join_all;
use serde::{Deserialize, Serialize};
use spelaion_config::{Config, canonical_folder, load};
use tokio::sync::RwLock;

use crate::disk::{self, Disk};

/// The most folders one window holds open (ADR-075 point 1).
pub const MAX_FOLDERS: usize = 10;

/// How often a disk that says at once that it is out of reach is asked again.
const ASK_AGAIN: Duration = Duration::from_secs(5);

/// Longer than any system waits for a disk.
const FOR_EVER: Duration = Duration::from_secs(24 * 60 * 60);

/// The file in the personal folder that remembers the open folders between runs.
const REMEMBERED_FILE: &str = "desktop-open-folders.json";
/// Where the one open folder was remembered before several could be: read once, to migrate.
const LEGACY_FILE: &str = "desktop-last-workspace.txt";

/// One open folder.
#[derive(Debug, Clone)]
pub struct OpenFolder {
    /// The path as it was chosen (what is remembered and shown in the recent folders).
    pub path: PathBuf,
    /// Its canonical root: the repository's when the path is inside one, else the path's. Two
    /// paths with the same root are one folder. It follows the repository that is there when the
    /// folder is read again, and stays while there is none, as on a branch without its
    /// `.spelaion`: what is open on its connections is known by it (SDB-837).
    pub root: PathBuf,
    /// This folder loaded alone with the personal layer, replaced whole on a reload. Without its
    /// disk, the personal layer and what it says of a folder that cannot be read.
    pub config: Arc<Config>,
    /// Tells this opening of the folder from a later one of the same root: a reload started
    /// before the folder was closed and opened again never lands in the new one.
    opened: u64,
    reading: Reading,
    /// The reading of the folders that `config` is from: an earlier one that ends later, since it
    /// waited for another folder's disk, does not replace it.
    read_in: u64,
    /// Reads it.
    disk: Disk,
    /// Says whether its disk answers: apart, so that nobody waits for a long reading to know it.
    probe: Disk,
}

/// Where the reading of an open folder stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Reading {
    /// Remembered from the last run, and not read since: `root` is only its path.
    NotYet,
    Read,
    /// Its disk did not answer. `read`: it was read before that, so `root` is known.
    NoAnswer {
        read: bool,
    },
}

impl OpenFolder {
    /// Whether its disk answers, as far as is known.
    pub fn answers(&self) -> bool {
        match self.reading {
            Reading::NotYet | Reading::Read => true,
            Reading::NoAnswer { .. } => false,
        }
    }

    fn has_root(&self) -> bool {
        match self.reading {
            Reading::NotYet => false,
            Reading::Read => true,
            Reading::NoAnswer { read } => read,
        }
    }

    /// The folder as `read`: it follows the repository that is there now, if there is one.
    fn install(&mut self, read: ReadFolder, read_in: u64) {
        if !self.has_root() || read.config.workspace_root.is_some() {
            self.root = read.root;
        }
        self.config = Arc::new(read.config);
        self.reading = Reading::Read;
        self.read_in = read_in;
    }
}

/// Why a folder could not be added or closed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FolderError {
    /// Already [`MAX_FOLDERS`] open.
    TooMany,
    /// The path is not a folder.
    NotAFolder(PathBuf),
    /// No open folder has this root.
    NotOpen(PathBuf),
    /// Its disk did not answer in time.
    NoAnswer(PathBuf),
}

impl std::fmt::Display for FolderError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            FolderError::TooMany => write!(
                f,
                "{MAX_FOLDERS} folders are open already: close one before opening another"
            ),
            FolderError::NotAFolder(path) => write!(f, "{} is not a folder", path.display()),
            FolderError::NotOpen(root) => write!(f, "{} is not open", root.display()),
            FolderError::NoAnswer(path) => {
                write!(f, "the disk of {} does not answer", path.display())
            }
        }
    }
}

/// The open folders, in the order they were opened, and the personal layer alone for when none
/// is open.
#[derive(Debug)]
pub struct OpenFolders {
    user_dir: PathBuf,
    folders: Vec<OpenFolder>,
    personal: Arc<Config>,
    next_opening: u64,
    readings: u64,
}

/// The canonical root of a folder loaded from `path`.
fn root_of(path: &Path, config: &Config) -> PathBuf {
    canonical_folder(config.workspace_root.as_deref().unwrap_or(path))
}

/// What stands for a folder that is not read: the personal layer, which refuses to a personal
/// connection what it would take from that folder (ADR-075 point 5).
fn unread(personal: &Config, path: &Path) -> Arc<Config> {
    let why = "this open folder's disk does not answer, so what it asks of a personal connection is not known: close the folder to connect without it";
    Arc::new(Config::without_folder(personal, path, why))
}

/// A folder read from its disk, to open it with [`OpenFolders::add_read`].
#[derive(Debug)]
pub struct ReadFolder {
    path: PathBuf,
    root: PathBuf,
    /// The path is a folder.
    there: bool,
    pub config: Config,
}

impl ReadFolder {
    fn read(path: &Path, user_dir: &Path) -> Result<Self, FolderError> {
        let config = load(Some(path), user_dir);
        // After it was read: a disk that went meanwhile left only a part of it.
        let there = match std::fs::metadata(path) {
            Ok(found) => found.is_dir(),
            Err(e) if disk::out_of_reach(&e) => {
                return Err(FolderError::NoAnswer(path.to_path_buf()));
            }
            Err(_) => false,
        };
        Ok(Self {
            path: path.to_path_buf(),
            root: root_of(path, &config),
            there,
            config,
        })
    }

    /// Reads `path` to open it, without holding the open folders, and gives up on a disk that does
    /// not answer (SDB-830). A thread of its own each time: a person asks for it, maybe since the
    /// disk is back while an earlier look still waits.
    pub async fn read_in_time(path: PathBuf, user_dir: PathBuf) -> Result<Self, FolderError> {
        Self::read_on(&Disk::default(), path, user_dir).await
    }

    async fn read_on(disk: &Disk, path: PathBuf, user_dir: PathBuf) -> Result<Self, FolderError> {
        let read = path.clone();
        disk.ask(disk::WAIT, move || Self::read(&read, &user_dir))
            .await
            .unwrap_or(Err(FolderError::NoAnswer(path)))
    }
}

/// Open folders read again ([`read_again`], [`back`]), to install them with
/// [`OpenFolders::install`].
#[derive(Debug)]
pub struct Readings {
    number: u64,
    read: Vec<(u64, ReadFolder)>,
    /// The openings whose disk did not answer.
    no_answer: Vec<u64>,
}

impl Readings {
    /// What was read of the folders, to be adopted by the trust store.
    pub fn configs(&self) -> impl Iterator<Item = &Config> {
        self.read.iter().map(|(_, read)| &read.config)
    }
}

/// Reads every open folder again, at the same time and without holding the list, but those whose
/// disk is known not to answer.
pub async fn read_again(folders: &RwLock<OpenFolders>) -> Readings {
    let (number, user_dir, asked) = {
        let mut folders = folders.write().await;
        folders.readings += 1;
        let asked: Vec<_> = folders
            .answering()
            .map(|f| (f.opened, f.disk.clone(), f.path.clone()))
            .collect();
        (folders.readings, folders.user_dir.clone(), asked)
    };
    let reading = asked.into_iter().map(|(opened, disk, path)| {
        let user_dir = user_dir.clone();
        async move { (opened, ReadFolder::read_on(&disk, path, user_dir).await) }
    });
    let mut readings = Readings {
        number,
        read: Vec::new(),
        no_answer: Vec::new(),
    };
    for (opened, read) in join_all(reading).await {
        match read {
            Ok(read) => readings.read.push((opened, read)),
            Err(_) => readings.no_answer.push(opened),
        }
    }
    readings
}

/// Asks the disk of every open folder, so that what is done next with what was read of them does
/// not wait for one that is gone; the ones that do not answer are marked.
pub async fn ask_disks(folders: &RwLock<OpenFolders>) {
    let asked: Vec<_> = folders
        .read()
        .await
        .answering()
        .map(|f| {
            let root = f.config.workspace_root.as_ref().unwrap_or(&f.path);
            (f.opened, f.probe.clone(), root.clone())
        })
        .collect();
    let asking = asked.into_iter().map(|(opened, probe, root)| async move {
        // As it is looked at for a connection's identity and its trust.
        let look = move || !matches!(root.canonicalize(), Err(e) if disk::out_of_reach(&e));
        (!probe.answers(look).await).then_some(opened)
    });
    let no_answer: Vec<u64> = join_all(asking).await.into_iter().flatten().collect();
    if !no_answer.is_empty() {
        folders.write().await.no_answer(&no_answer);
    }
}

/// The open folder `root` (as listed) read again, once its disk answers; nothing when it is not
/// one that does not answer, or it is closed. One thread at a time waits for the disk, for as long
/// as the system does, and what it says counts only as that it is back: the folder is read then,
/// and in time.
pub async fn back(folders: &RwLock<OpenFolders>, root: &Path) -> Option<Readings> {
    loop {
        let (opened, disk, path, user_dir) = {
            let folders = folders.read().await;
            let folder = folders.find(root).filter(|f| !f.answers())?;
            (
                folder.opened,
                folder.disk.clone(),
                folder.path.clone(),
                folders.user_dir.clone(),
            )
        };
        let looked = path.clone();
        let there = disk.ask(FOR_EVER, move || looked.is_dir()).await;
        if there == Some(true)
            && let Ok(read) = ReadFolder::read_on(&disk, path, user_dir).await
        {
            let mut folders = folders.write().await;
            folders.readings += 1;
            return Some(Readings {
                number: folders.readings,
                read: vec![(opened, read)],
                no_answer: Vec::new(),
            });
        }
        tokio::time::sleep(ASK_AGAIN).await;
    }
}

impl OpenFolders {
    /// `paths` open in this order (the remembered ones, and the one a launch names), to be read
    /// with [`read_again`]: the window does not wait for their disks. Then those that are not
    /// folders any more are left out, a root is open once, and no more than [`MAX_FOLDERS`].
    pub fn open(user_dir: &Path, paths: &[PathBuf]) -> Self {
        let personal = Arc::new(load(None, user_dir));
        let mut folders = Self {
            user_dir: user_dir.to_path_buf(),
            folders: Vec::new(),
            personal: personal.clone(),
            next_opening: 0,
            readings: 0,
        };
        for path in paths {
            let config = unread(&personal, path);
            folders.push(path.clone(), path.clone(), config, Reading::NotYet);
        }
        folders
    }

    fn push(&mut self, path: PathBuf, root: PathBuf, config: Arc<Config>, reading: Reading) {
        self.next_opening += 1;
        self.folders.push(OpenFolder {
            path,
            root,
            config,
            opened: self.next_opening,
            reading,
            read_in: self.readings,
            disk: Disk::default(),
            probe: Disk::default(),
        });
    }

    /// Opens a folder after the others; nothing open is closed. The same root again is the folder
    /// already open (its index is returned), which is read now if it was not, or its disk did not
    /// answer.
    pub fn add_read(&mut self, read: ReadFolder) -> Result<usize, FolderError> {
        if !read.there {
            return Err(FolderError::NotAFolder(read.path));
        }
        let same = |f: &OpenFolder| f.root == read.root || (!f.has_root() && f.path == read.path);
        if let Some(index) = self.folders.iter().position(same) {
            if self.folders[index].reading != Reading::Read {
                self.readings += 1;
                let folder = &mut self.folders[index];
                // Not the ones of before: their looks may still wait.
                (folder.disk, folder.probe) = (Disk::default(), Disk::default());
                folder.install(read, self.readings);
            }
            return Ok(index);
        }
        if self.folders.len() >= MAX_FOLDERS {
            return Err(FolderError::TooMany);
        }
        self.readings += 1;
        self.push(read.path, read.root, Arc::new(read.config), Reading::Read);
        Ok(self.folders.len() - 1)
    }

    /// Closes the folder of `root` (as listed) and returns it, without asking its disk. The caller
    /// closes its sessions; the personal ones and other folders' stay.
    pub fn close(&mut self, root: &Path) -> Result<OpenFolder, FolderError> {
        let index = self
            .folders
            .iter()
            .position(|f| f.root == root)
            .ok_or_else(|| FolderError::NotOpen(root.to_path_buf()))?;
        Ok(self.folders.remove(index))
    }

    fn find(&self, root: &Path) -> Option<&OpenFolder> {
        self.folders.iter().find(|f| f.root == root)
    }

    fn answering(&self) -> impl Iterator<Item = &OpenFolder> {
        self.folders.iter().filter(|f| f.answers())
    }

    /// Refused when the folder `root` (as listed) is open and its disk does not answer.
    pub fn refuse_unread(&self, root: &str) -> Result<(), FolderError> {
        match self.find(Path::new(root)) {
            Some(folder) if !folder.answers() => Err(FolderError::NoAnswer(folder.path.clone())),
            Some(_) | None => Ok(()),
        }
    }

    /// Every open folder, in the order they were opened.
    pub fn folders(&self) -> &[OpenFolder] {
        &self.folders
    }

    /// The configuration the page shows: the last folder opened, or the personal layer alone.
    pub fn shown(&self) -> Arc<Config> {
        self.folders
            .last()
            .map_or_else(|| self.personal.clone(), |f| f.config.clone())
    }

    /// The path of that folder, if there is one and it was read.
    pub fn shown_path(&self) -> Option<String> {
        let shown = self.folders.last().filter(|f| f.reading == Reading::Read)?;
        Some(shown.path.display().to_string())
    }

    /// What the tabs of the open folder `root` (as listed) are kept under: its repository, which
    /// is its root, or nothing while it has none. `None`: it is not open.
    pub fn tab_scope(&self, root: &str) -> Option<String> {
        self.folders
            .iter()
            .find(|f| f.root.display().to_string() == root)
            .map(|f| match f.config.workspace_root {
                Some(_) => root.to_owned(),
                None => String::new(),
            })
    }

    /// Every open folder's configuration, in the order they were opened (what a personal
    /// connection reads, `Resolver::with_open_folders`).
    pub fn configs(&self) -> Vec<Arc<Config>> {
        self.folders.iter().map(|f| f.config.clone()).collect()
    }

    /// Installs `readings`: each folder only into the same opening of it (one closed, or closed and
    /// opened again, in the meantime is left as it is), and never into another folder. Two that are
    /// in the same repository now are one folder, the first. `personal`: the personal layer alone,
    /// read again too.
    pub fn install(&mut self, readings: Readings, personal: Config) {
        let Readings {
            number,
            read,
            mut no_answer,
        } = readings;
        self.personal = Arc::new(personal);
        no_answer.retain(|opened| {
            let mut folders = self.folders.iter();
            folders.any(|f| f.opened == *opened && f.read_in < number)
        });
        self.no_answer(&no_answer);
        for (opened, read) in read {
            let Some(index) = self.folders.iter().position(|f| f.opened == opened) else {
                continue;
            };
            let folder = &mut self.folders[index];
            if !read.there && !folder.has_root() {
                // Remembered, and not a folder any more.
                self.folders.remove(index);
            } else if folder.read_in < number {
                folder.install(read, number);
            }
        }
        for folder in self.folders.iter_mut().filter(|f| !f.answers()) {
            folder.config = unread(&self.personal, &folder.path);
        }
        let mut roots = HashSet::new();
        self.folders.retain(|f| roots.insert(f.root.clone()));
        self.folders.truncate(MAX_FOLDERS);
    }

    /// The disks of these openings do not answer: what was read of them stays out until they do
    /// ([`back`]).
    pub fn no_answer(&mut self, opened: &[u64]) {
        for folder in self.folders.iter_mut() {
            if folder.answers() && opened.contains(&folder.opened) {
                folder.reading = Reading::NoAnswer {
                    read: folder.has_root(),
                };
                folder.config = unread(&self.personal, &folder.path);
            }
        }
    }

    /// The paths to remember, in order.
    pub fn paths(&self) -> Vec<PathBuf> {
        self.folders.iter().map(|f| f.path.clone()).collect()
    }

    /// The paths that can be looked at.
    pub fn answering_paths(&self) -> Vec<PathBuf> {
        self.answering().map(|f| f.path.clone()).collect()
    }
}

/// What the remembered file holds.
#[derive(Debug, Serialize, Deserialize)]
struct Remembered {
    schema_version: u32,
    folders: Vec<PathBuf>,
}

/// The folders open when the app last ran, in order. Without the file, the one folder of the
/// older single-path file, once (it is then remembered in the new file). Nothing: none.
pub fn remembered(user_dir: &Path) -> Vec<PathBuf> {
    let file = user_dir.join(REMEMBERED_FILE);
    if let Ok(text) = std::fs::read_to_string(&file) {
        return serde_json::from_str::<Remembered>(&text)
            .map(|r| r.folders)
            .unwrap_or_default();
    }
    let legacy = std::fs::read_to_string(user_dir.join(LEGACY_FILE))
        .ok()
        .map(|text| PathBuf::from(text.trim()))
        .filter(|path| !path.as_os_str().is_empty());
    let folders: Vec<PathBuf> = legacy.into_iter().collect();
    if !folders.is_empty() {
        let _ = remember(user_dir, &folders);
    }
    folders
}

/// Remembers the open folders for the next run: replaced whole (a crash never leaves half a
/// list) and owner-only when new, like the personal folder's other files.
pub fn remember(user_dir: &Path, folders: &[PathBuf]) -> std::io::Result<()> {
    let _ = std::fs::create_dir_all(user_dir);
    let text = serde_json::to_string_pretty(&Remembered {
        schema_version: 1,
        folders: folders.to_vec(),
    })
    .map_err(std::io::Error::other)?;
    spelaion_config::atomic_file::replace(
        &user_dir.join(REMEMBERED_FILE),
        text.as_bytes(),
        spelaion_config::atomic_file::NewFileMode::OwnerOnly,
    )
    .map_err(|e| std::io::Error::other(e.to_string()))
}

/// The keys of the sessions that belong to the folder of `root`: those whose connection is that
/// folder's. Personal connections' sessions (no folder) and other folders' are never among them.
pub fn sessions_of<'a>(
    sessions: impl Iterator<Item = (&'a String, Option<&'a Path>)>,
    root: &Path,
) -> Vec<String> {
    sessions
        .filter(|(_, folder)| *folder == Some(root))
        .map(|(key, _)| key.clone())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    impl OpenFolders {
        fn add(&mut self, path: &Path) -> Result<usize, FolderError> {
            self.add_read(ReadFolder::read(path, &self.user_dir)?)
        }

        /// Reads every folder again; the disks of `stuck` do not answer.
        fn read(&mut self, stuck: &[&Path]) -> Readings {
            self.readings += 1;
            let (no_answer, read): (Vec<_>, Vec<_>) = self
                .answering()
                .partition(|f| stuck.contains(&f.path.as_path()));
            let read = read.iter().map(|f| {
                let read = ReadFolder::read(&f.path, &self.user_dir).unwrap();
                (f.opened, read)
            });
            Readings {
                number: self.readings,
                read: read.collect(),
                no_answer: no_answer.iter().map(|f| f.opened).collect(),
            }
        }

        fn read_and_install(&mut self, stuck: &[&Path]) {
            let readings = self.read(stuck);
            self.install(readings, load(None, &self.user_dir));
        }

        fn roots(&self) -> Vec<PathBuf> {
            self.folders.iter().map(|f| f.root.clone()).collect()
        }
    }

    /// `paths` open as when the app starts, once they were read.
    fn started(dirs: &Dirs, paths: &[PathBuf]) -> OpenFolders {
        let mut open = OpenFolders::open(&dirs.user(), paths);
        open.read_and_install(&[]);
        open
    }

    struct Dirs {
        base: PathBuf,
    }

    impl Dirs {
        fn new(name: &str) -> Self {
            let base = std::env::temp_dir().join(format!(
                "spelaion-open-folders-{name}-{}",
                std::process::id()
            ));
            let _ = std::fs::remove_dir_all(&base);
            std::fs::create_dir_all(base.join("user")).unwrap();
            Self { base }
        }

        fn user(&self) -> PathBuf {
            self.base.join("user")
        }

        /// A repository folder (it has a `.spelaion` folder).
        fn repo(&self, name: &str) -> PathBuf {
            let path = self.base.join(name);
            std::fs::create_dir_all(path.join(".spelaion")).unwrap();
            path
        }
    }

    impl Drop for Dirs {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.base);
        }
    }

    #[test]
    fn adding_keeps_the_open_folders_and_closing_takes_out_only_that_one() {
        let dirs = Dirs::new("add-close");
        let (a, b) = (dirs.repo("a"), dirs.repo("b"));
        let mut open = OpenFolders::open(&dirs.user(), &[]);
        assert!(open.folders().is_empty());
        assert_eq!(
            open.shown().workspace_root,
            None,
            "the personal layer alone"
        );

        open.add(&a).unwrap();
        open.add(&b).unwrap();
        let a_root = canonical_folder(&a);
        assert_eq!(open.roots(), [a_root.clone(), canonical_folder(&b)]);
        assert_eq!(open.configs().len(), 2);
        // The page shows the last one opened.
        assert_eq!(open.shown().workspace_root.as_deref(), Some(b.as_path()));

        assert_eq!(open.close(&a_root).unwrap().root, a_root);
        assert_eq!(open.paths(), std::slice::from_ref(&b));
        assert_eq!(
            open.close(&a_root).unwrap_err(),
            FolderError::NotOpen(a_root)
        );
    }

    #[test]
    fn an_eleventh_folder_is_refused_with_a_message() {
        let dirs = Dirs::new("eleven");
        let mut open = OpenFolders::open(&dirs.user(), &[]);
        for i in 0..MAX_FOLDERS {
            open.add(&dirs.repo(&format!("r{i}"))).unwrap();
        }
        let refused = open.add(&dirs.repo("one-too-many")).unwrap_err();
        assert_eq!(refused, FolderError::TooMany);
        assert!(refused.to_string().contains("close one"), "{refused}");
        assert_eq!(open.folders().len(), MAX_FOLDERS);
        // A folder already open is still found.
        assert_eq!(open.add(&dirs.base.join("r3")).unwrap(), 3);
    }

    #[test]
    fn the_same_canonical_root_is_not_opened_twice() {
        let dirs = Dirs::new("twice");
        let a = dirs.repo("a");
        std::fs::create_dir_all(a.join("sub/deeper")).unwrap();
        let mut open = OpenFolders::open(&dirs.user(), &[]);
        assert_eq!(open.add(&a).unwrap(), 0);
        // Another spelling of it, and a folder inside the repository: the same folder.
        assert_eq!(open.add(&a.join("sub/../")).unwrap(), 0);
        assert_eq!(open.add(&a.join("sub/deeper")).unwrap(), 0);
        assert_eq!(open.folders().len(), 1);
        assert_eq!(
            open.add(&dirs.base.join("missing")).unwrap_err(),
            FolderError::NotAFolder(dirs.base.join("missing"))
        );
    }

    /// At the start nothing is read before there is a window, and nothing is forgotten (SDB-836).
    #[test]
    fn a_remembered_folder_whose_disk_does_not_answer_is_open_and_waits() {
        let dirs = Dirs::new("start-no-answer");
        let (a, b) = (dirs.repo("a"), dirs.repo("b"));
        let sub = b.join("sub");
        std::fs::create_dir_all(&sub).unwrap();
        let mut open = OpenFolders::open(&dirs.user(), &[a.clone(), sub.clone()]);
        assert!(open.configs().iter().all(|c| c.workspace_root.is_none()));

        open.read_and_install(&[&sub]);
        assert_eq!(open.paths(), [a.clone(), sub.clone()], "remembered");
        assert_eq!(open.answering_paths(), std::slice::from_ref(&a));
        let answers: Vec<bool> = open.folders().iter().map(OpenFolder::answers).collect();
        assert_eq!(answers, [true, false]);
        assert_eq!(open.shown_path(), None);
        // Nothing asks it again, nor loses that it has not answered.
        open.read_and_install(&[]);
        assert!(!open.folders()[1].answers());
        // Its root is not known, so it is listed, refused and closed by its path.
        let listed = open.folders()[1].root.clone();
        assert_eq!(listed, sub);
        assert_eq!(
            open.tab_scope(&listed.display().to_string()).as_deref(),
            Some("")
        );
        let refused = open.refuse_unread(&listed.display().to_string());
        assert_eq!(refused, Err(FolderError::NoAnswer(sub.clone())));
        assert_eq!(
            open.refuse_unread(&canonical_folder(&a).display().to_string()),
            Ok(())
        );

        // Chosen again once it answers, it is the same folder, in its place.
        assert_eq!(open.add(&sub).unwrap(), 1);
        assert_eq!(open.roots(), [canonical_folder(&a), canonical_folder(&b)]);
        assert!(open.folders()[1].answers());
    }

    /// SDB-836.
    #[test]
    fn a_folder_whose_disk_stops_answering_stays_and_closes_without_it() {
        let dirs = Dirs::new("stops");
        let (a, b, c) = (dirs.repo("a"), dirs.repo("b"), dirs.repo("c"));
        let mut open = started(&dirs, &[a.clone(), b.clone(), c.clone()]);
        let roots = open.roots();
        open.no_answer(&[open.folders()[1].opened]);
        assert_eq!(open.roots(), roots);
        let config = &open.configs()[1];
        assert_eq!(config.workspace_root, None, "nothing of it is used");
        assert!(config.unread.is_some(), "and it is known to be missing");
        // The others are read again; it is not, and what was asked before does not bring it back.
        open.read_and_install(&[]);
        assert!(!open.folders()[1].answers());
        assert!(open.configs()[1].unread.is_some());
        assert_eq!(open.shown().workspace_root.as_deref(), Some(c.as_path()));

        // Its disk is not looked at: there is nothing on it any more.
        std::fs::remove_dir_all(&b).unwrap();
        assert_eq!(open.close(&roots[1]).unwrap().root, roots[1]);
        assert_eq!(open.paths(), [a, c]);
    }

    /// A launch or a person opens one while the folders of last time are still being read.
    #[test]
    fn a_remembered_folder_opened_again_before_it_was_read_is_read_then() {
        let dirs = Dirs::new("start-add");
        let (a, b) = (dirs.repo("a"), dirs.repo("b"));
        let mut open = OpenFolders::open(&dirs.user(), &[a.clone(), b.clone()]);
        let first = open.read(&[&b]);
        assert_eq!(open.add(&b).unwrap(), 1);
        assert_eq!(open.folders()[1].root, canonical_folder(&b));
        assert_eq!(open.shown().workspace_root.as_deref(), Some(b.as_path()));
        // The first reading, which gave up on it, ends after it.
        open.install(first, load(None, &dirs.user()));
        assert_eq!(open.roots(), [canonical_folder(&a), canonical_folder(&b)]);
        assert!(open.folders()[1].answers(), "it was read since");
    }

    #[test]
    fn a_reading_that_ends_late_does_not_replace_a_later_one() {
        let dirs = Dirs::new("late-reading");
        let a = dirs.repo("a");
        let mut open = started(&dirs, std::slice::from_ref(&a));
        let early = open.read(&[]);
        std::fs::create_dir_all(a.join(".spelaion/connections")).unwrap();
        std::fs::write(
            a.join(".spelaion/connections/orders.toml"),
            "schema_version = 1\nengine = \"sqlite\"\ndatabase = \"app.db\"\n",
        )
        .unwrap();
        open.read_and_install(&[]);
        assert_eq!(open.shown().connections.len(), 1);
        open.install(early, load(None, &dirs.user()));
        assert_eq!(open.shown().connections.len(), 1);
    }

    /// A file that is a pipe is read when somebody writes it: as a disk that does not answer.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_disk_that_does_not_answer_is_given_up_once_and_its_folder_comes_back() {
        let dirs = Dirs::new("stuck");
        let (a, b) = (dirs.repo("a"), dirs.repo("b"));
        let file = b.join(".spelaion/connections/orders.toml");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        let made = std::process::Command::new("mkfifo").arg(&file).status();
        assert!(made.unwrap().success());
        let pipe = dirs.base.join("pipe");
        std::fs::hard_link(&file, &pipe).unwrap();

        let refused = ReadFolder::read_in_time(b.clone(), dirs.user());
        let folders = RwLock::new(OpenFolders::open(&dirs.user(), &[a.clone(), b.clone()]));
        let (refused, readings) = tokio::join!(refused, read_again(&folders));
        assert_eq!(refused.unwrap_err(), FolderError::NoAnswer(b.clone()));
        folders
            .write()
            .await
            .install(readings, load(None, &dirs.user()));
        assert_eq!(folders.read().await.answering_paths(), [a]);

        // Whoever looks now does not wait for it.
        let asked = std::time::Instant::now();
        ask_disks(&folders).await;
        let readings = read_again(&folders).await;
        assert!(asked.elapsed() < disk::WAIT / 2);
        folders
            .write()
            .await
            .install(readings, load(None, &dirs.user()));

        // Its disk answers: what waited ends, and the folder is read again.
        std::fs::remove_file(&file).unwrap();
        std::fs::write(
            &file,
            "schema_version = 1\nengine = \"sqlite\"\ndatabase = \"app.db\"\n",
        )
        .unwrap();
        let both = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&pipe);
        std::thread::sleep(Duration::from_millis(200));
        drop(both.unwrap());
        let back = back(&folders, &b).await.unwrap();
        folders
            .write()
            .await
            .install(back, load(None, &dirs.user()));
        let folders = folders.into_inner();
        assert_eq!(folders.roots()[1], canonical_folder(&b));
        assert_eq!(folders.shown().connections.len(), 1);
    }

    #[test]
    fn a_restart_opens_the_same_folders_and_an_old_single_folder_file_is_migrated() {
        let dirs = Dirs::new("remember");
        let (a, b) = (dirs.repo("a"), dirs.repo("b"));
        // Before several folders: one path in the old file.
        std::fs::write(dirs.user().join(LEGACY_FILE), format!("{}\n", a.display())).unwrap();
        assert_eq!(remembered(&dirs.user()), std::slice::from_ref(&a));
        assert!(dirs.user().join(REMEMBERED_FILE).is_file(), "migrated once");

        let mut open = OpenFolders::open(&dirs.user(), &remembered(&dirs.user()));
        open.add(&b).unwrap();
        remember(&dirs.user(), &open.paths()).unwrap();
        // The next run: the same folders in the same order, whatever the old file says.
        std::fs::write(dirs.user().join(LEGACY_FILE), "/elsewhere").unwrap();
        let again = OpenFolders::open(&dirs.user(), &remembered(&dirs.user()));
        assert_eq!(again.paths(), [a.clone(), b.clone()]);
        // A remembered folder that is gone is left out.
        std::fs::remove_dir_all(&a).unwrap();
        let without_a = started(&dirs, &remembered(&dirs.user()));
        assert_eq!(without_a.paths(), [b]);
    }

    #[test]
    fn a_restored_folder_is_trusted_or_not_as_it_was() {
        let dirs = Dirs::new("trust");
        let (a, b) = (dirs.repo("a"), dirs.repo("b"));
        let open = started(&dirs, &[a.clone(), b.clone()]);
        let mut trust = spelaion_config::TrustStore::load(&dirs.user()).unwrap();
        trust.trust(&open.folders()[0].config).unwrap();
        remember(&dirs.user(), &open.paths()).unwrap();

        let again = started(&dirs, &remembered(&dirs.user()));
        let trust = spelaion_config::TrustStore::load(&dirs.user()).unwrap();
        let trusted: Vec<bool> = again
            .folders()
            .iter()
            .map(|f| {
                f.config
                    .workspace_root
                    .as_deref()
                    .is_some_and(|root| trust.is_trusted(root))
            })
            .collect();
        assert_eq!(trusted, [true, false]);
    }

    #[test]
    fn a_reload_lands_only_in_the_same_opening_of_its_folder() {
        let dirs = Dirs::new("reload");
        let (a, b) = (dirs.repo("a"), dirs.repo("b"));
        let mut open = started(&dirs, &[a.clone(), b.clone()]);
        let readings = open.read(&[]);
        // A is closed and opened again while its reload runs: that reload is stale.
        open.close(&canonical_folder(&a)).unwrap();
        open.add(&a).unwrap();
        let (b_before, a_before) = (
            open.folders()[0].config.clone(),
            open.folders()[1].config.clone(),
        );
        open.install(readings, load(None, &dirs.user()));
        assert!(
            Arc::ptr_eq(&open.folders()[1].config, &a_before),
            "A's new opening kept"
        );
        assert!(
            !Arc::ptr_eq(&open.folders()[0].config, &b_before),
            "B reloaded"
        );
    }

    /// Opened on a branch without its `.spelaion`, a folder has nothing kept under it until it is
    /// read again with it (SDB-829).
    #[test]
    fn a_folders_tabs_have_their_key_once_its_repository_is_there() {
        let dirs = Dirs::new("late-repository");
        let a = dirs.base.join("a");
        std::fs::create_dir_all(&a).unwrap();
        let mut open = started(&dirs, std::slice::from_ref(&a));
        let root = |path: &Path| canonical_folder(path).display().to_string();
        assert_eq!(open.tab_scope(&root(&a)).as_deref(), Some(""));

        dirs.repo("a");
        open.read_and_install(&[]);
        assert_eq!(open.tab_scope(&root(&a)), Some(root(&a)));
        assert_eq!(open.tab_scope(&root(&dirs.user())), None, "not open");
    }

    /// Opened by a folder inside it, a repository is listed by its own root once it is one, so
    /// closing it closes what is open on its connections (SDB-837).
    #[test]
    fn a_folder_follows_the_repository_that_appears_above_it() {
        let dirs = Dirs::new("repository-above");
        let (a, b, sub) = (dirs.base.join("a"), dirs.repo("b"), dirs.base.join("a/sub"));
        std::fs::create_dir_all(&sub).unwrap();
        let mut open = started(&dirs, &[sub.clone(), b.clone(), a.clone()]);
        let (a_root, b_root) = (canonical_folder(&a), canonical_folder(&b));
        assert_eq!(
            open.roots(),
            [canonical_folder(&sub), b_root.clone(), a_root.clone()]
        );

        dirs.repo("a");
        open.read_and_install(&[]);
        assert_eq!(open.roots(), [a_root.clone(), b_root.clone()], "one folder");
        assert_eq!(open.paths(), [sub, b]);
        // On a branch without it, it is still the folder of what is open on its connections.
        std::fs::remove_dir_all(a.join(".spelaion")).unwrap();
        open.read_and_install(&[]);
        assert_eq!(open.roots(), [a_root.clone(), b_root]);
        assert_eq!(open.close(&a_root).unwrap().root, a_root);
    }

    #[test]
    fn closing_a_folder_closes_its_sessions_only() {
        let (a, b) = (PathBuf::from("/work/a"), PathBuf::from("/work/b"));
        let sessions: Vec<(String, Option<PathBuf>)> = vec![
            ("tab-1".into(), Some(a.clone())),
            ("meta:a".into(), Some(a.clone())),
            ("tab-2".into(), None),
            ("tab-3".into(), Some(b.clone())),
        ];
        let keys = sessions_of(sessions.iter().map(|(k, f)| (k, f.as_deref())), &a);
        assert_eq!(keys, ["tab-1", "meta:a"]);
    }
}
