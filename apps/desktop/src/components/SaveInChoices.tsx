// Where a new or imported connection goes (ADR-075 point 8): one of the open folders, or personal.
// With one open folder it reads as before ("Project" or "Personal"); with several, each is a choice
// of its own, named as the explorer names its group. A folder without `.spelaion` can be chosen too:
// saving makes it, and `firstFileHint` says so (SDB-889). A pasted connection is always personal
// (ADR-030) and never asks.

import type { TFunction } from "i18next";
import { useTranslation } from "react-i18next";
import type { OpenFolderItem } from "../bindings";
import { folderNames } from "../folders";
import { useApp } from "../store";

/** The folder offered first: the last repository folder opened (the one the page shows when it
 *  is a repository), or null when none is open. */
export function defaultRepository(folders: OpenFolderItem[]): string | null {
  return folders.filter((folder) => folder.repository).at(-1)?.root ?? null;
}

/** What saving makes in the chosen folder, when it has no `.spelaion` yet; null when it has one. */
export function firstFileHint(t: TFunction<"connections">, folders: OpenFolderItem[], chosen: string | null): string | null {
  const folder = folders.find((item) => item.root === chosen);
  if (!folder || folder.repository) return null;
  return t("fields.firstFileHint", { folder: folderNames(folders).get(folder.root) ?? folder.path });
}

export function SaveInChoices({ name, personal, repository, disabled, labelClassName, onChoose }: {
  /** The radio group's name. */
  name: string;
  personal: boolean;
  /** The chosen folder's root, when not personal. */
  repository: string | null;
  /** Neither can change (an edited connection stays where it is). */
  disabled: boolean;
  labelClassName?: string;
  onChoose(choice: { personal: boolean; repository: string | null }): void;
}) {
  const { t } = useTranslation("connections");
  const openFolders = useApp((s) => s.openFolders);
  const names = folderNames(openFolders);
  const chosen = repository ?? defaultRepository(openFolders);
  return (
    <>
      {openFolders.length < 2 ? (
        <label className={labelClassName} title={openFolders.length === 0 ? t("fields.projectNeedsFolder") : undefined}>
          <input type="radio" name={name} checked={!personal} disabled={disabled || openFolders.length === 0} onChange={() => onChoose({ personal: false, repository: openFolders[0]?.root ?? null })} />{" "}
          {t("fields.project")}
        </label>
      ) : (
        openFolders.map((folder) => (
          <label key={folder.root} className={labelClassName} title={folder.path}>
            <input type="radio" name={name} checked={!personal && chosen === folder.root} disabled={disabled} onChange={() => onChoose({ personal: false, repository: folder.root })} />{" "}
            {names.get(folder.root) ?? folder.path}
          </label>
        ))
      )}
      <label className={labelClassName}>
        <input type="radio" name={name} checked={personal} disabled={disabled} onChange={() => onChoose({ personal: true, repository: null })} />{" "}
        {t("fields.personal")}
      </label>
    </>
  );
}
