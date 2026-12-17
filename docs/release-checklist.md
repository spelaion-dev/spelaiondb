# Release checklist: Linux and macOS by hand

Windows has the smoke test; Linux has a shorter pass and macOS has no CI job at all. Before a
release is tagged, a person runs this list on a real Linux desktop (with a Secret Service) and on
a real Mac, on the release's own installers. An agent on the Windows machine cannot run it.

## Get the installers

Push the release pull request's head as a rehearsal, which builds the installers without
publishing them (`.github/workflows/release.yml`):

    git push origin origin/dev:refs/heads/release-test/vX.Y.Z

Download the installers from that run's artifacts, and delete the branch afterwards.

## The pass, once per system

Start from an account or a machine without SpelaionDB settings, or say that it had them.

1. **Install and first run.** Linux: the `.deb` or `.rpm` and the AppImage. macOS: the `.dmg`
   for the machine's processor, opened as the README says. The app starts, and the window draws
   its text and icons.
2. **A saved password.** Add a connection to a server with its password saved. Quit, start the app
   again and connect: it does not ask (the keychain). On Linux, say which Secret Service it was
   (GNOME Keyring, KWallet, …).
3. **An SSH tunnel with a key from the agent.** Load a key with `ssh-add`, start the app from the
   desktop's launcher (not from that terminal) and connect through the tunnel.
4. **A `.sql` file.** Open one, edit it, save it, quit and start again. Also open one from the file
   manager.
5. **An AI client.** On the MCP server page, install the entry into one client, then ask it to
   list the connections.
6. **Keys, clipboard and window.** Run a statement with the keyboard, copy cells and paste them
   into another program and back into the grid, open a file dialog, change the interface size in
   Settings, and quit with a transaction open: the app asks.

## After publishing

7. **The update notice.** With the previous release installed, start the app. The AppImage and
   the macOS app offer "Install and restart", and after it the version is the new one and nothing
   ran by itself. A `.deb` or `.rpm` install says to install the new package and opens the release
   page.
8. **The docs site.** A few minutes after the tag, `https://spelaion.dev/db/docs/` shows the new
   version's release notes and its reference pages (command line, MCP tools, engines, shortcuts,
   configuration files). If it still shows the previous version, run `spelaiondb-doc`'s deploy
   workflow by hand and give it the tag, then look again.
9. **The docs pictures.** The release carries `docs-manifest.json` and the `docs-*.png` files it
   lists. They come from the tag's "Windows smoke test" run; if its "Docs pictures" job
   failed, run that workflow again on the tag from the Actions page. The release is not held back
   by it.

## Never checked on these systems

Gaps that merged pull requests declared and nothing has closed since. Try what you can, and remove
a line here once somebody has checked it.

| System | What | From |
|---|---|---|
| Linux | Ctrl+V into the result grid | SDB-207 |
| Linux | Keyboard layouts, the wheel, scaling, a keychain, AppImage and rpm | SDB-205 |
| Linux | The update notice of an installed `.deb` | SDB-223 |
| Linux | Paste from the clipboard under Wayland | #140 |
| Linux, macOS | Charts and their PNG export | #90 |
| Linux, macOS | Geometry values on the map | #114 |
| Linux, macOS | Interface size (WebKit's zoom) | #322 |
| Linux, macOS | Following foreign keys, dragging connections between folders, tab shortcuts | #64, #67, #56 |
| Linux, macOS | The system notification when a long script ends | #53 |
| macOS | The keychain's read-back of saved passwords, and its prompts | #125 |
| macOS | The desktop window under its Content Security Policy | #332 |
| macOS | The plugins of an installed app run | #245, #225 |
| macOS | Opening a folder, `.sql` file or connection from outside the app | #341 |
| macOS | Closing an AWS SSM tunnel stops the Session Manager plugin | #149 |
| macOS | Importing a `Connections.plist` that TablePlus for Mac wrote | #80 |
| Linux, macOS | A screen reader on the grid, dialogs and charts | SDB-64 (cancelled) |

## Report

Add a comment to the release pull request: for each system its version and desktop, each step
passed or failed (with a work item for what failed), and what nobody could run.
