# DBeaver fixtures

A DBeaver project folder (`General/.dbeaver/data-sources.json`) read by `tests/dbeaver.rs`.
Nothing here is a real connection: the address is the repository's Docker PostgreSQL
(`testing/docker`) and the password in one command is made up.

## How it was made
**Not written by a real DBeaver.** It was written by hand, with the keys DBeaver's own
serializer writes, read from DBeaver's public source (branch `devel`):

- `DataSourceSerializerModern.java` (`plugins/org.jkiss.dbeaver.registry`): a connection's shell
  commands sit in `configuration.events`, one object per event, keyed by the event's name; each
  has `enabled`, `show-panel`, `wait-process`, `wait-process-timeout` (only when waiting),
  `terminate-at-disconnect`, `pauseAfterExecute`, `workingDirectory` and `command` (the last two
  only when not empty). Disabled commands are written too, with `enabled: false`.
- `RegistryConstants.java` (same plugin): the literal key names above.
- `DBPConnectionEventType.java` (`plugins/org.jkiss.dbeaver.model`): the four events,
  `BEFORE_CONNECT`, `AFTER_CONNECT`, `BEFORE_DISCONNECT` and `AFTER_DISCONNECT`; DBeaver reads an
  unknown key as `BEFORE_CONNECT`.

The connection has a command before connecting and after disconnecting (enabled), one after
connecting (disabled) and one before disconnecting whose URL holds a password. Replace this file
with one a real DBeaver wrote when one is at hand.
