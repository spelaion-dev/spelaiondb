# MongoDB Atlas, Firestore and CouchDB

## MongoDB Atlas DNS seeds

A MongoDB connection can name a DNS seed in its **Host** field, for example
`mongodb+srv://cluster.example.mongodb.net`. Keep the port at its default and put the user,
password and database in their own fields: a whole credential-bearing Atlas URL is not a host.

```toml
schema_version = 1
engine = "mongodb"
host = "mongodb+srv://cluster.example.mongodb.net"
database = "shop"
user = "shop-user"
password = { secret = "keychain" }
```

How the seed is resolved:

- SpelaionDB queries `_mongodb._tcp.<host>` for SRV records and `<host>` for TXT, using this
  machine's DNS configuration, before opening a route.
- Every SRV target must be within the seed's parent domain.
- One target and its DNS port are used for the session. SpelaionDB does not discover other
  members, poll DNS or retry a query: reconnect to resolve again.
- At most one TXT record is accepted, and only `authSource` and `replicaSet` may come from it.
  Any other option, repeated option, invalid target or failed lookup stops the connection.

SRV always requires TLS with a trusted certificate for the resolved server name, even when the
connection's TLS setting asks for less. With an SSH network profile, the tunnel's target is the
resolved server and DNS port, and the real hostname is kept for TLS. TLS is never weakened to
make a route work. SRV with Kubernetes forwarding is not supported.

Tested against a local DNS stand-in and a local TLS replica set, including through SSH. A real
Atlas cluster has **not been tested**.

## Firestore

A Firestore connection names its database as Google does:
`projects/<project>/databases/<database>`, where the default database is `(default)`.

```toml
schema_version = 1
engine = "firestore"
database = "projects/shop-prod/databases/(default)"
password = { secret = "keychain" }
```

### Sign in to Google's Firestore

Leave **Emulator address** empty. SpelaionDB connects to `firestore.googleapis.com` with
verified TLS and sends the credential to no other host. Put the credential in **Service account
key or access token**:

- **A service account key.** Paste the whole JSON file Google gives. SpelaionDB keeps four of
  its fields in the system keychain (the account's e-mail, the key's id, the private key and
  the project), signs one-hour tokens with the key and renews them while the connection is
  open.
- **Your own Google account.** In the connection file, use a reference that prints a token, for
  example `password = { secret = "cmd:gcloud auth print-access-token" }`. Such a token is not
  renewed: when Google refuses it after an hour, reconnect.

SpelaionDB never reads `GOOGLE_APPLICATION_CREDENTIALS`, gcloud's own files or the metadata
server.

### Use the emulator

Type its address and port. It is reached over plain HTTP and takes no credential, so the form
asks for none, and a connection file with a host and a password is refused.

### Write queries

Queries use the query builder of Firestore's own libraries. SpelaionDB reads each one and sends
Firestore the exact query it read:

```js
collection("users").where("age", ">=", 18).orderBy("age", "desc").limit(50)
collectionGroup("orders").where("status", "in", ["paid", "sent"])
doc("users/alice")
```

| Part | Allowed |
| --- | --- |
| Methods | `where`, `orderBy`, `limit`, `offset`, `select` and an optional `get()` |
| Operators | `==`, `!=`, `<`, `<=`, `>`, `>=`, `array-contains`, `array-contains-any`, `in`, `not-in` |
| Values | JSON, plus `timestamp("…")` and `ref("path")` |

Anything else, writes included, is refused before it is sent.

### Read the results

Results show one row per document: `_id` first (the document's id, or its path in a collection
group), then the fields of the first rows as typed columns, and last a `…` column with whatever
did not fit. Opening a collection in the explorer shows its first 200 documents.

**Not available:** writes, read-only mode and AI agents, subcollections in the explorer and
aggregations.

Tested against Google's emulator; Google's servers themselves have **not been tested**.

## CouchDB

A CouchDB connection reaches CouchDB 3 through its HTTP API (port 5984 by default), with TLS
when the connection asks for it. The user and password log in with HTTP Basic; without a user,
the server answers as it answers anyone. JWT and proxy authentication are not supported.

**Database** is optional for a server administrator, whose explorer lists every database. Any
other user names a database there: CouchDB lets only administrators list the server's
databases, so the explorer shows just that one.

### Write requests

Requests are written as CouchDB's documentation writes them: a method, a path from `/` and an
optional JSON body on the lines below. A script holds several; each starts with a method at the
start of a line, and `#` starts a comment line:

```http
# Open orders, newest first
POST /orders/_find
{"selector": {"status": "open"}, "sort": [{"created": "desc"}], "limit": 50}

GET /orders/_design/reports/_view/by_customer?group=true
```

- The path is plain. `%` escapes, `..`, `//`, `#` and a host are refused before anything is
  sent, so read a document whose id needs escaping with `_find` or `_all_docs` instead. Query
  parameters go after `?`, each once.
- A running request can be cancelled.

### Confirmations

Before anything runs, SpelaionDB asks before deleting a database, a design document or an index,
and before `_purge`. On a `prod`/`production` connection it also asks before any write, and
before what it does not classify: the server's configuration, nodes and sessions, `_users`,
`_replicator`, replications, a database's `_security`, and a design document's `_show`, `_list`,
`_update` and `_rewrite` functions.

### Read the results

- A Mango query shows one row per document, `_id` and `_rev` first. When no index served the
  query, CouchDB's warning comes as a notice.
- A view, `_all_docs` and `_changes` show one row per element.
- A document or any other answer shows as one row.
- Columns are the fields of the first rows, as typed columns, with a last `…` column for
  whatever did not fit.

### Use the explorer

The explorer lists each database, with `_all_docs`, each design document (Mango indexes marked
as such) and each design document's views. Opening `_all_docs` runs a Mango query and opening a
view reads it, 200 rows at most; opening a design document shows it.

**Not available:** read-only mode and AI agents, and results streamed as they arrive (an answer
is read whole, up to 64 MiB).

Tested against CouchDB 3.5.3, directly and through SSH.
