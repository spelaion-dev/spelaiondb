# MongoDB Atlas, Firestore and CouchDB

## MongoDB Atlas

Write the cluster's DNS seed in **Host**, for example
`mongodb+srv://cluster.example.mongodb.net`, keep the default port, and put the user, password
and database in their own fields, not in the URL.

- SpelaionDB looks the seed up when it connects and uses one of the cluster's servers. Reconnect
  to look it up again.
- It always uses TLS with a trusted certificate, whatever the connection's TLS setting says.
- It works through an SSH tunnel, but not through Kubernetes.

Tested against a local stand-in; a real Atlas cluster has **not been tested**.

## Firestore

**Database** is written as Google writes it: `projects/<project>/databases/<database>`, where the
default database is `(default)`.

### Sign in to Google

Leave **Emulator address** empty, and put your credential in **Service account key or access
token**:

- **A service account key:** paste the whole JSON file Google gives. SpelaionDB keeps it in the
  system keychain and renews its tokens while the connection is open.
- **Your own Google account:** in the connection file, use a command that prints a token, such as
  `password = { secret = "cmd:gcloud auth print-access-token" }`. Such a token lasts an hour:
  when Google refuses it, reconnect.

SpelaionDB never reads `GOOGLE_APPLICATION_CREDENTIALS` or gcloud's own files.

To use the **emulator**, type its address and port instead. It takes no credential.

### Write queries

Queries use the query builder of Firestore's own libraries:

```js
collection("users").where("age", ">=", 18).orderBy("age", "desc").limit(50)
collectionGroup("orders").where("status", "in", ["paid", "sent"])
doc("users/alice")
```

You can use `where`, `orderBy`, `limit`, `offset`, `select` and `get()`, with Firestore's
operators (`==`, `<`, `array-contains`, `in`…) and JSON values, plus `timestamp("…")` and
`ref("path")`. Anything else is refused before it is sent, and so is a date that does not exist,
such as February 30, or a value with more than 20 lists and maps one inside another.

Results show one row per document: `_id` first, then the fields as columns, and a last `…`
column with whatever did not fit. Opening a collection in the explorer shows its first 200
documents.

### Change documents

A write changes one document:

```js
collection("users").add({"name": "Alice", "age": 30})
doc("users/alice").set({"name": "Alice"})
doc("users/alice").set({"city": "Lugo"}, {"merge": true})
doc("users/alice").update({"address.city": "Vigo"})
doc("users/alice").delete()
```

- `add` creates a document, and its result shows the `_id` Firestore gave it.
- `set` **replaces the whole document**, or creates it. With `{"merge": true}` it changes only the
  fields you give.
- `update` changes fields of a document that already exists. A key with dots is a field inside
  another.
- `delete` deletes that document. Its subcollections stay, as Firestore keeps them.

In `set` and `update`, a field can also take one of Firestore's special values:

```js
doc("users/alice").update({
  "visits": increment(1),
  "lastSeen": serverTimestamp(),
  "tags": arrayUnion("vip", "beta"),
  "pending": arrayRemove("welcome"),
  "address.door": deleteField()
})
```

- `serverTimestamp()` is the server's time when it applies the write.
- `increment(n)` adds `n` to the number there. Use a negative number to subtract. If the field does
  not exist, it writes `n`.
- `arrayUnion(…)` adds to a list the elements it does not have, and `arrayRemove(…)` takes them
  out. Write the elements one by one, not as a list. If the field does not exist, `arrayRemove`
  leaves an empty list.
- `deleteField()` removes the field. In `set` it needs `{"merge": true}`.

**To change one field inside another with `update`, write its path with dots:**
`update({"stats.visits": increment(1)})`. With `update({"stats": {"visits": increment(1)}})` you
replace all of `stats`: its other fields are lost and `visits` is left at `1`.

**A field of another type is replaced, with no error:** `increment(5)` on a text leaves `5`, and
`arrayUnion` or `arrayRemove` on something that is not a list leaves a list without what was there.

`add` does not take them: use `doc("users/<id>").set(…)` with an id of your own.

A connection type that confirms data changes, such as Production, asks before each of them. If the
connection is lost before Firestore answers, or Google's server fails, the message says that the
write may have been applied: check the data before you run it again, because a second `add` creates
another document and a second `increment` counts twice.

**Not available:** writes that change several documents by a filter, transactions, read-only mode
and AI agents, subcollections in the explorer and aggregations. Tested against Google's emulator
only.

## CouchDB

CouchDB 3, through its HTTP API (port 5984 by default), with a user and password or with none.
**Database** is optional for a server administrator, whose explorer lists every database; any
other user names their database there.

### Write requests

Write requests as CouchDB's documentation does: a method, a path and an optional JSON body on the
lines below. A script can hold several, and `#` starts a comment line:

```http
# Open orders, newest first
POST /orders/_find
{"selector": {"status": "open"}, "sort": [{"created": "desc"}], "limit": 50}

GET /orders/_design/reports/_view/by_customer?group=true
```

The path is written plainly: `%` escapes and `..` are refused, so read a document whose id needs
escaping with `_find` or `_all_docs`. A running request can be cancelled.

SpelaionDB asks before deleting a database, a design document or an index, and before `_purge`.
On a Production connection it also asks before any write.

### Read the results

- A Mango query shows one row per document, `_id` and `_rev` first. When no index served it,
  CouchDB's warning comes as a notice.
- A view, `_all_docs` and `_changes` show one row per element; any other answer, one row.

The explorer lists each database with `_all_docs`, its design documents and their views, and
opens each with at most 200 rows.

**Not available:** read-only mode and AI agents, and answers larger than 64 MiB.
