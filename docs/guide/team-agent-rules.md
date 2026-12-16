# Rules for AI agents on team connections

## Which functions agents may call

A connection lets agents call only its engine's harmless built-in functions plus the ones its
file names in `[mcp] functions` (see [Functions agents may call](mcp-functions.md)).

That list is how a team extends what agents may call without loosening Production. It lives in
the connection's file, so it is reviewed in pull requests and pinned by trust like any other
field. Nothing personal can add to a repository's connection, and no connection type can add
names.

## Require approval of every agent write

A team can require a person's approval of every agent's write on its connections. Set
`confirm_agent_writes = true` on a type in `.spelaion/connection-types.toml` (**Approve each
write from AI agents** in Settings → Connection types):

```toml
[types.prod]
confirm_agent_writes = true
```

- Like the type's other safeguards it only adds up: in each person's Settings it shows ticked
  and cannot be unticked, and no personal file switches it off.
- Its connections then ask before each agent's write even when they say `writes = "allow"`, and
  with SpelaionDB closed those writes are refused.
- The built-in Production type does not ask by default, so a team that wants it on Production
  sets it on `[types.prod]`.
- A change to the setting in the team's file is reviewed, like any change to a type, before it
  applies.

Each connection can also ask on its own with `[mcp] writes = "confirm"` (**Agents can: Write
after I approve** in the form).
