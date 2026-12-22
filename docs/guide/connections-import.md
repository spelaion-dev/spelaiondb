# Importing from other clients

SpelaionDB can bring in the connections other database clients already have, so you do not type
them again: DBeaver, DataGrip (and the other JetBrains IDEs), TablePlus, HeidiSQL, MySQL
Workbench 8.0, pgAdmin and Beekeeper Studio.

Choose **Import connections from another client…**, in the Add connection window, the sidebar or
the command palette. The window shows how many connections each client has on this computer.
Pick one, or choose its folder or export file when SpelaionDB does not find it (HeidiSQL on
Linux and macOS needs a settings file exported from HeidiSQL).

Then choose the connections to import:

- **Folder:** where they go, and whether to keep the client's folders inside it. A folder
  you already have is used under its own name; a new one is named in lower case, with `-` for spaces.
- **Passwords:** tick **Store the passwords … saved in the system keychain** to keep them;
  otherwise they are asked when connecting.
- **A name already taken:** skip it, import it as a copy or replace the existing one.

SSH tunnels and SOCKS proxies come along as network profiles, shared by the connections that use
them. Settings SpelaionDB has no place for are listed as not imported.

Once imported, they are ordinary connections: see [Adding connections](connections.md).
