# Dialects

- `crates/spelaion-dialect`: each engine's `Dialect` (statement splitting, quoting, code
  ranges), one file per engine, with their tests. Only text: no network, no native library.
  They are the core's rules, not the driver's (ADR-041): the core takes an engine's dialect
  from `for_engine` (`spelaion-core`'s `dialect_of`); a driver has none to give, and
  uses its engine's file only for what it writes itself (the names in its catalog queries,
  the words it must recognise in a statement it sends). A new engine's dialect is added here,
  with its name in `for_engine`. MySQL's splitter (`mysql.rs`) counts a statement written only
  as executable comments (how `mysqldump` writes views and triggers) as a statement, and reads
  quotes as the session's `sql_mode` does (`NO_BACKSLASH_ESCAPES`, `ANSI_QUOTES`):
  `Dialect::with_sql_mode` gives the session's dialect, which `spelaion-core`'s `sql_mode.rs`
  reads when the session opens and after a statement that names `sql_mode`. A server that
  accepts a `sql_mode` and ignores it (GreptimeDB, `ServerFamily::has_no_sql_mode`) gets
  `Dialect::without_sql_mode`, which nothing the session says changes. GreptimeDB's `LIKE`
  also refuses any escape but `\`, on its MySQL and its PostgreSQL port
  (`ServerFamily::like_escapes_only_with_backslash`): its session's dialect says so
  (`Dialect::like_escapes_with_backslash`), and what writes a `LIKE` with an `ESCAPE` for a
  session asks it (`table_data.rs`, SDB-730). The explorer's name filters, which a plugin writes
  as `LIKE … ESCAPE '!'`, are not sent to it: `health.rs`'s `Tracked` applies them (SDB-748). T-SQL batches
  (`GO`, `BEGIN … END`) are split in `sqlserver.rs`; a `DECLARE` keeps the rest of its batch,
  where its variables live (the guard still checks each statement in it). The remote
  SQLite check (`remote.rs`, ADR-065 step 6) reads SQLite's scanner through `sqlite.rs`'s
  `statement_start` and `code_line_starts`, both built from `SqliteScanner`'s regions, and keeps
  only the `sqlite3` shell's own line rules (a line starting with `.` or `#`) to itself: it is
  what keeps a dot-command away from the server's shell, so any change to SQLite's scanner
  needs `remote.rs`'s tests too.
- White space is one rule for every splitter (SDB-434): Unicode's, as `str::trim` reads it
  (a no-break space, a vertical tab, U+2028, U+3000 too). `lib.rs`'s `is_white_space_at` says
  whether a byte is white space, `white_space_before` whether a word may start after it (and
  so a `$tag$` body, an `E'…'` string or a prefixed string such as Oracle's `q'…'`, SDB-515), and
  `trimmed` makes every span, `None` for a statement of white space alone. A new dialect
  uses them, never `is_ascii_whitespace` or a trim of its own.
- `tests/split_properties.rs` (SDB-156) generates scripts from each dialect's tricky pieces
  and checks that they split back into their statements, and that any text splits without a
  panic into spans that lose nothing but comments, white space and separators (read with the
  dialect's own `code_ranges`). A new dialect gets its pieces there (`extra_atoms`, and a
  property of its own for blocks or separators); a change to a splitter keeps them passing.
  `SPELAION_FUZZ_CASES=<n>` runs a long local fuzz (see `CONTRIBUTING.md`).
  `readers_agree_with_the_splitter` (ADR-065 step 1, SDB-452) compares each dialect's readers
  with its splitter: every statement reads alike with `code_ranges` alone and in its script,
  and COPY data follows only a statement whose first word, read the splitter's way, is `COPY`.
  A disagreement it finds gets a bug card and an entry in `KNOWN`, which lets through only
  statements of that shape; the card's fix takes the entry out, and no other change to a
  dialect goes in with the test.
- ADR-065 (SDB-157): each SQL dialect gets one lexical scanner, a lazy sequence of regions
  (`scanner.rs`: `Region`, `RegionKind`) that the splitter, `code_ranges`, `copy_data` and the
  guard's fallback all read, instead of each scanning the text its own way. PostgreSQL has moved
  (SDB-453): `PostgresScanner` in `postgres.rs` is its only reader of quotes, comments, `$tag$`
  bodies, psql lines and COPY data; `split_statements`, `code_ranges` and `copy_stdio`'s word
  reader read its regions, and a new PostgreSQL rule goes into the scanner alone. A psql line
  starts at a `\` where a statement could begin (no code yet in it), wherever that is on its
  line (`select 1;\echo x` too, as psql reads it), and runs to the line's end (SDB-514); a `\`
  after code is SQL, which the server refuses. `copy_data`
  reads one span's text (the scanner on that text), never the whole script, so a dump is not
  scanned once per statement. MySQL and MariaDB have moved too (SDB-454): `MysqlScanner` in
  `mysql.rs` reads quotes as the session's `sql_mode` does (`Quoting`, from `with_sql_mode`),
  `DELIMITER` lines (a `MetaLine`, code as a whole, never a statement) and executable comments
  (`ExecutableComment`, which make their statement one); `split`, `code_ranges` and
  `first_word` read its regions. The classifier's raw-text check for executable comments
  (`reject_mysql_executable_comments`, SDB-116) deliberately stays off the scanner. Its `--`
  opens a comment before exactly the bytes the server's lexer takes (`my_isspace` or
  `my_iscntrl`): 0x00 to 0x20 and 0x7f, nothing else and nothing outside ASCII over utf8mb4
  (`dashes_open_comment_before`, SDB-662, checked byte by byte on MySQL 8.4 and MariaDB 11.4);
  a change there needs the same check on both servers.
  SQL Server has moved as well (SDB-455): `SqlServerScanner` in `sqlserver.rs` reads quotes,
  `[names]`, nested comments, `GO` lines (a statement end, code; a `--` comment after the `GO`
  is a comment), `BEGIN … END` blocks and the rest of a batch a `DECLARE` or a module takes;
  `split`, `code_ranges`, `first_word` and `counts_rows` read its regions, and it gives the
  guard its first word (`Dialect::first_word`). SQLite has moved (SDB-456): `SqliteScanner` in
  `sqlite.rs` reads quotes and comments through `skip_quote_or_comment` and keeps a
  `CREATE [TEMP] TRIGGER`'s `BEGIN … END` depth from the statement's first words; `split` and
  `code_ranges` read its regions.
  DuckDB has moved (SDB-456): its statements end at a `;` outside what `opening` in `duckdb.rs`
  reads (strings, `E'…'` too, quoted names, nested comments, `$tag$` bodies), so its scanner is
  `scanner.rs`'s `SemicolonScanner` given that `opening`; `split` and `code_ranges` read its
  regions through `scanner.rs`'s `statements` and `code_ranges`. A dialect whose words decide
  nothing about where a statement ends moves the same way: an `Opening` of its own, the shared
  scanner.
  Oracle has moved (SDB-456): `OracleScanner` in `oracle.rs` reads strings (`q'[…]'`, `N'…'`),
  names and comments through `opening`, ends any statement at a line holding only `/` and
  decides at a statement's first code whether it is a PL/SQL unit (`is_plsql`, whose words read
  `opening` too; the guard calls it). `skip_non_code` is `opening` without the kind.
  ClickHouse has moved (SDB-456): its `opening` in `clickhouse.rs` reads strings, names (both
  with backslash escapes), `--` and `# ` comments, nested block comments and `$tag$` heredocs,
  for the `SemicolonScanner`. A comment opener that needs something after it is read where its
  statement ends as the server reads the trimmed statement that is sent (SDB-516, checked
  against ClickHouse 25.8, MySQL 8.4 and MariaDB 11.4): ClickHouse's `# ` with only white space
  after it up to the statement's end is code (the server refuses a lone `#`), and MySQL's and
  MariaDB's `--` with only white space before the statement's end is a comment (`--` at the end
  of a query is one to the server).
  Trino has moved (SDB-456): `opening` in `trino.rs` is standard SQL's reading (`'…'`, `"…"`,
  `--`, block comments that do not nest), which the standard dialect (`standard.rs`, the Flight
  SQL engines) reads too, through `trino::split` and `trino::code_ranges`.
  Dremio (SDB-472) was written on the `SemicolonScanner`: `opening` in `dremio.rs` reads `--`
  and `//` line comments, each ended at a carriage return or a line feed (Calcite's lexer), and
  hands everything else to `trino::opening`. What showed each rule is in `engines-standard-sql-and-more.md` and in
  the Flight SQL plugin's `tests/dremio_reading.rs`.
  Hive has moved (SDB-456): `opening` in `hive.rs` reads HiveQL's strings (`'…'` and `"…"`,
  backslash escapes), backquoted names and comments for Hive, Spark, Kyuubi and Impala alike;
  `spark_opening` then reads Spark's and Kyuubi's comments their own way (see below).
  Spanner has moved (SDB-456): `opening` in `spanner.rs` reads GoogleSQL's `'…'` and `"…"`
  strings (triple-quoted too), backquoted names and `--`, `#` and block comments.
  Databend has moved (SDB-456): `opening` in `databend.rs` reads its strings and names
  (backslash escapes, doubled quotes), backticked names, `--` and block comments and `$$`
  bodies.
  TDengine has moved (SDB-456): `TdengineScanner` in `tdengine.rs` reads strings, backquoted
  names and comments through `opening`, and keeps what its splitter decides with: whether the
  statement's code holds a word, and where its first code is (leading comments are left out of
  what is sent). `words`, which the guard's `statement_class` and `refuse_statement` read,
  reads the scanner's code ranges.
  Firebird (SDB-319) was written on a scanner: `FirebirdScanner` in `firebird.rs` reads
  strings (`q'{…}'` too), names and comments through `opening`, takes `SET TERM` at a
  statement's start as a `MetaLine` with no statement that changes the terminator, and, while the
  terminator is `;`, keeps a PSQL module whole (`is_psql`: `EXECUTE BLOCK`, `CREATE`/`ALTER`/
  `RECREATE` of a procedure, function, trigger or package) by its `BEGIN`/`CASE` … `END` depth;
  before its body, a `;` ends it only without an `AS` or with `EXTERNAL`. A statement that,
  read on its own, holds a `SET TERM` line, or a command line after a `;`, is refused
  (`refuse_client_lines`, SDB-663): under `SET TERM ^` that line is SQL of the statement, on
  its own a client's, and neither is SQL the server runs. The property test keeps that
  difference in `HARMLESS`, its list of disagreements that stay.
  CQL has moved (SDB-456): `CqlScanner` in `cql.rs` reads strings, names, `$$` bodies and `--`,
  `//` and block comments through `opening`, and keeps the statement's words as it goes, so it
  tells an unapplied `BEGIN … BATCH` (whose `;` do not end it) without reading the statement
  again at every `;`. `words` and `batch_class`, which the guard reads, read the scanner's code
  ranges.
  OrientDB (SDB-346) was written on a scanner: `OrientdbScanner` in `orientdb.rs` reads
  `'…'` and `"…"` strings (backslash escapes, never a doubled quote), backtick names as the
  server's lexer does (the longest name: a backtick after a backslash ends it only when no later
  backtick can) and `/* */` comments that do not nest; `--`, `//` and `#` are code (the server
  refuses them as comments, and `#12:0` is a record). A `;` inside `{ … }` of the code (a script
  block, JSON content, a `MATCH` pattern) does not end the statement. Its guard reads tokens of
  the scanner's code: `LET`, `PROFILE`, a block's statements and a statement inside
  parentheses are read as what they run, the worst of them deciding. Every rule was checked
  against OrientDB 3.2.58; it has no client command lines (`@rid` is code).
  Couchbase's SQL++ (SDB-332) was written on a scanner too: `CouchbaseScanner` in
  `couchbase.rs` reads `'…'` (a backslash escapes, or the quote is doubled), `"…"` (a backslash
  escapes; never doubled) and backtick names (a backslash escapes, or the backtick is doubled),
  `-- …` line comments and `/* … */` comments that do not nest (an optimizer hint `/*+ … */` is
  one); `#` and `//` are code. A statement ends at any `;` outside them. Its guard reads tokens of
  the scanner's code: an `UPDATE` or `DELETE` is bounded by its own `WHERE` or `USE KEYS` (not a
  subquery's), every `DROP` drops, users, buckets, roles and prepared statements are unknown, and
  a statement inside parentheses is read as what it runs. `refuse_statement` refuses a
  transaction (`BEGIN`, `START`, `COMMIT`, `ROLLBACK`, `SAVEPOINT`, `SET TRANSACTION`): the
  service ties one to a `txid` no later request carries. `browse_statement` splits the plugin's
  `bucket.scope` schema at its last `.`. Every rule was checked against Couchbase Server 8.0.2
  (Community); it has no client command lines.
  SurrealDB (SDB-334) was written on a scanner too: `SurrealScanner` in `surrealdb.rs` reads
  `'…'` and `"…"` strings (backslash escapes, also after a prefix such as `d'…'`), names in
  backticks or `⟨…⟩`, `/* */` comments that do not nest and `--`, `#` and `//` line comments. A
  `/` where no value has ended (a statement's start, a sign) starts a regular expression, read
  as a literal; after a value it divides; after a word the scanner reads a division, and
  `refuse_statement` refuses a statement where a `/` after a keyword (`KEYWORDS`) would hide a
  quote, a comment, a `;` or a bracket if the server read it as a regular expression (its parser
  decides: `value / 2` is one, `in / 2` a division). A `;` inside `{ … }` does not end the
  statement, and neither does one inside a transaction: from a statement starting with `BEGIN`
  to the `;` after one starting with `COMMIT` or `CANCEL` is one statement, sent in one request.
  Its guard reads the scanner's tokens: `LET`, blocks (told from objects by `key:`), statements
  in parentheses and every statement of a transaction are read as what they run; `fn::`,
  `http::` and `api::` calls are unknown. `USE`, and `COMMIT` or `CANCEL` on their own, are
  refused. Checked against SurrealDB 4.0.1; it has no client command lines.
  Harper's SQL (SDB-335, ADR-096) is AlaSQL 4.22's, on `HarperScanner` in `harper.rs`: `'…'` and
  `"…"` are both strings (a backslash escapes; a doubled quote is two strings AlaSQL joins), names
  are in backticks or brackets (a `[` after `@` opens an array), `-- …` and `/* … */` comments do
  not nest, `#` and `//` are code. A statement ends at a `;` outside them and **starts at its
  first word**: the comments before it are not part of it, because Harper names a statement by
  the text before its first space. `refuse_statement` refuses what Harper would still misread: a
  first word not followed by a space (a line break, a tab, a sign), a statement that begins with
  a comment or a sign, and `--` or `/*` inside a backtick name (AlaSQL strips comments before
  parsing, without minding backticks). The guard reads Harper's four statements; anything else is
  unknown. `browse_statement` returns `None` for a name that cannot be written (`writable_name`:
  no backtick, `'`, `--` or `/*`). Every rule was checked against Harper 5.4.3; it has no client
  command lines.
  Every SQL dialect has moved: a rule a splitter learns (a quote, a meta line, white space)
  goes into its scanner alone, and every reader has it.
  Client command lines (ADR-078, SDB-466): every SQL dialect's scanner reads a line that starts
  with `@` and an ASCII letter, with no code yet in the statement and only white space before
  it since its line's start or since the statement's start, whichever is later
  (`scanner::command_line`, given the scanner's `start`): `a;@x 'b` is one after `a;`, as the
  statement reads on its own (ADR-110, SDB-541). It is a `MetaLine` statement of its own, with
  no strings or comments in it, up to the line's end; anywhere else an `@` is what it was (a string, `SELECT` then `@x := 1`,
  Spanner's `@{…}` hint). Every SQL dialect's `refuse_statement` refuses it
  (`refuse_client_command`: a known command that nothing resolves, `@export` for good, an
  unknown `@word`). CQL, TDengine, OrientDB, SurrealDB, Couchbase and Harper, which are not SQL (ADR-056), have none. A new SQL dialect
  checks for the line where a statement could begin and refuses it the same way
  (`tests/command_lines.rs`). A MySQL or MariaDB statement under a custom `DELIMITER` that,
  read on its own, holds a command line or a `DELIMITER` line after a `;` is refused too
  (`refuse_client_lines`, SDB-657): on its own `;` ends statements and the line is a client's,
  in its script it is SQL of the statement, and neither is SQL the server runs. The property
  test keeps that difference in `HARMLESS`, its list of disagreements that stay. Every dialect but SQL Server answers
  `None` to `first_word` for now, and the guard reads the word through its `code_ranges`.
- **Where a line comment ends** (SDB-551) is each server's, checked by sending
  `SELECT 1 AS a <comment> c\r, 2 AS b` (two columns: a lone carriage return ends it; one: it
  does not), with `\n` and with no break as controls. `lib.rs`'s `line_break_from` and
  `through_line_break` end a comment at either break; `lib.rs`'s
  `a_line_comment_ends_at_a_carriage_return_where_its_server_ends_it` keeps the table below,
  `split_properties.rs`'s `carriage_return_comments` gives each such dialect a `… \r` comment,
  and guard.rs's `a_drop_behind_a_line_comment_ended_by_a_carriage_return_asks` a DROP behind
  one. A new dialect is checked the same way, and a change here needs its server again.
  - **At a carriage return or a line feed**: PostgreSQL 17 (`psql -c`), DuckDB 1.5.6 (its
    Python API, and GizmoSQL over Flight SQL), SQL Server 2022 (`EXEC` of a string with
    `NCHAR(13)`), Trino 479 and Presto 0.295 (`/v1/statement`), the Spanner emulator 1.5.28
    (`--` and `#`, `executeSql`), Hive 4.0.1 (JDBC), Cassandra 5.0.9 (`--` and `//`, the
    Python driver), Firebird 5.0.3 (`EXECUTE STATEMENT` with `ASCII_CHAR(13)`), Couchbase
    8.0.2 (Query Service), Harper 5.4.3 (`sql` operation), Neo4j 5.26 (`//`, HTTP API) and
    Dremio (SDB-472). From their lexers' source, not run: Spark's and Kyuubi's
    carriage returns (`SqlBaseLexer.g4`) and Impala's (`sql-scanner.flex`). H2 2.5.252 was run (SDB-665).
  - **H2 has a reading of its own** (`StandardDialect::h2`, SDB-665, run against 2.5.252):
    `//` is a line comment, block comments nest and backquotes quote a name. Each hid a `DROP`
    from the standard reading. HSQLDB 2.7.4 scans `//` too, but its parser refuses every
    statement that holds it, a nested comment or a backquote, so it keeps the standard reading.
    H2's `[…]` names, which only `MODE=MSSQLServer` takes, are not read for the split:
    `Dialect::other_split` reads them, and the guard asks when it cuts the script elsewhere
    (SDB-709).
  - **At a line feed only**: MySQL 8.4 and MariaDB 11.4 (`--` and `#`, `PREPARE` of a string
    with `CHAR(13)`), SQLite 3.37 and libSQL 0.24.33, Oracle 26ai (`DBMS_SQL.PARSE` with
    `CHR(13)`), ClickHouse 25.8 (`--` and `#`), Databend 1.2.881, TDengine 3.3.6, SurrealDB
    4.0.1 (`--`, `#`, `//`) and InfluxDB 3.12.2 (DataFusion).
  - **A server not known** (`flightsql`, a plugin's engine) is `LineCommentEnd::Unknown`: read
    as GizmoSQL and H2 are, and `Dialect::line_comment_end_unknown` has the guard ask before
    text after a lone carriage return in a `--` comment (ADR-079, point 6, SDB-666; guard.rs's
    `comment_carriage_returns`). InfluxDB 3 connects as `flightsql`, so it asks there too. An
    engine whose answer is known says so with another `LineCommentEnd` and is not asked.
  - **Spark goes on past a backslash right before a line feed** (`spark_opening` in `hive.rs`,
    SDB-666): `SqlBaseLexer.g4`'s `'--' ('\\\n' | ~[\r\n])*`, checked with the parsers of
    3.5.10 and 4.3.0 (not before a carriage return). Kyuubi is read the same, since it hands the statement to
    its engine (Spark unless it is set to another). Hive's (`HiveLexerParent.g`) and Impala's
    (`sql-scanner.flex`) lexers have no such rule. The guard's `Lexical` asks the dialect
    (`continues_line_comments`), so a `WHERE` in the continued comment does not count.
  - **Block comments nest on Spark and Kyuubi, not on Hive or Impala** (`spark_comment_end` in
    `hive.rs`, SDB-714): read to its first `*/`, `/* /* */ ' */ drop table t` was an open string
    and its `DROP` did not ask. A `/*+` inside a comment opens nothing, so
    `/* /*+ */ drop table t` drops; a statement's own hint (`/*+ … */`) is read to its first
    `*/`. Checked with the parsers of Spark 3.5.10 and 4.3.0 (`sqlParser.parsePlan`, which the
    Thrift server uses too), not through Kyuubi. Spark 3.0 and older do
    not nest, and Spark's `master` also nests a `/*+` inside a comment: `Dialect::other_comments`
    gives those two readings (`SPARK_OTHERS`, not run against those versions), and the guard judges
    each statement as each reads it and asks when one is riskier (`versions_risk`,
    `Risk::OtherCommentEnd`, ADR-118, SDB-721). It is not `other_split`: the script is cut at the
    same places. A restricted session setup must pass as all of them read it (`setup_allowed`).
    `Dialect::comment_ranges` gives each reading's comments from its scanner, so one that touches
    a string (`'a'/* … */`) is blanked too (SDB-723); a dialect that answers `None` has them found
    between its code ranges (guard.rs's `comments_between`), only up to the first string there.
    `tests/spark_comments.rs`.
  - **HSQLDB 2.7** (its `Scanner`'s source, not run) runs a `--` comment to the first
    carriage return after it, past any line feed, and only with none to the first line feed
    (`hsqldb_opening` in `standard.rs`). A carriage return the core does not send (only white
    space after it up to a `;` or the end) does not count, so a statement reads alike alone
    and in its script.
  - Not read by a server: MongoDB's and Firestore's languages are the core's own (ADR-056),
    and OrientDB has no line comments.
- **The HTTP request language** (`http.rs`, ADR-056) is one `HttpDialect` named after each
  engine that speaks it: Elasticsearch, OpenSearch, Solr, Meilisearch and CouchDB. What they
  share is the reading (`split`: a request starts at a method at a line's start outside a JSON
  body, `#` lines are comments; `to_request`: one method, one plain path from `/` without
  escapes, dot segments or a host, query parameters decoded and unique, a JSON body read whole)
  and `validate_path`. What is each engine's is its guard routes and what the explorer opens:
  the search engines' in `request_class` and `browse_statement` themselves, CouchDB's in its
  own module, `http/couchdb.rs`, which `request_class` and `browse_statement` hand CouchDB's
  requests to before any search engine rule. A new HTTP engine gets a module of its own the same
  way, and its routes are matched by name, never by falling into another engine's `_` arm.
