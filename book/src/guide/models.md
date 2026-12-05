# Embedding Models

Graphersal databases can hold Model2Vec embedding models for vector search (see the Graphersal
book at <https://graphersal.dev>). A model is a blob inside a Store. graphersal-server keeps ONE
copy of each model for the whole server and shares it with every database that uses it.

## How the server keeps models

- One copy of every model blob lives in `models/blobs/<2 hex>/<sha256>` (the Store's own blob
  layout).
- Each database that holds the model gets a **hard link** to that file in its
  `store/blobs/`. For the engine it is an ordinary blob file: a database's delete or prune
  removes only its link, and an export embeds the bytes.
- Every create, clone, import and restore links the new database's model blobs before the
  database appears. At start the server does the same for every idle database.
- `models/models.toml` is a derived index, rebuilt at every listing and model change. Edits to
  it are lost.

Where the file system refuses hard links (another file system, FAT/exFAT, most SMB shares, FUSE
mounts) the blob is **copied** instead: correct, but no disk saving. The server logs a warning
and shows it in an import's notes, in the model's row and in the database's row.

## List the models

```bash
graphersal-server models list --dir ./srv
```

Each model shows its repository, identity, licence, size, the databases using it and the
`needs-model` databases waiting for it. The web UI's Models tab shows the same.

## Add a model

From a Model2Vec model directory on the server's machine:

```bash
graphersal-server models add /models/potion-base-8M --dir ./srv
```

A directory that does not name its repository and licence needs them:

```bash
graphersal-server models add /models/my-model --repo org/my-model --license mit --dir ./srv
```

From a tar archive of a model directory (uncompressed `.tar` or gzip-compressed `.tar.gz`):

```bash
tar -czf model.tar.gz -C /models/potion-base-8M .
graphersal-server models add model.tar.gz --dir ./srv
```

The archive must be POSIX ustar; the model directory is its root or its only top directory.
zstd, bzip2, xz and `.zip` are not taken. The archive is unpacked safely into `tmp/` first and
refused as a whole for absolute paths, `..`, links, devices, more than 1000 entries or nesting
deeper than 16 directories.

From a packed snapshot that carries models:

```bash
graphersal-server models add /data/with-models.gsnap --dir ./srv
```

From Hugging Face, downloaded by the server itself (into `tmp/` first, then into `models/`):

```bash
graphersal-server models download minishlab/potion-base-8M --dir ./srv
graphersal-server models download org/model --revision v1.0 --dir ./srv   # a branch, tag or commit
```

Through a running server the download runs there (the web UI's Models tab shows its progress
and has Cancel; `models download --cancel` stops it from the console); the console waits for
its end and prints the model's identity and **licence**, with warnings about passing it on (an
unknown or non-commercial licence, custom terms, a gated repository). Read them before you hand
databases holding the model to others. One download runs at a time. The server process's
environment decides where from: `GRAPHERSAL_HF_ENDPOINT` names a mirror (default
`https://huggingface.co`), `HF_TOKEN` the token of a gated or private repository (accept its
terms on the hub with that account first). Set them where the server starts (the service unit,
`docker run -e`, the shell of `start`).

From another computer: the web UI's Models tab uploads a `.gsnap` or a `.tar`/`.tar.gz` with a
progress bar ("A file from this computer"). The upload limit is `server.toml`'s `[limits]
upload_bytes`.

After a model is added, every plain `needs-model` database waiting for it gets it and becomes
`unloaded`, ready to load.

## Databases that need a model

A snapshot may name a model without carrying it (an export with `--no-models`), and a Store may
lack a model's blob. At the import:

- when `models/` holds the model, the import takes it from there;
- otherwise the database is created in the state **`needs-model`** (the model's repository is
  shown). It cannot load until the model is added.

Fix it by adding the model, from any source above, or by its repository when `models/` already
holds it. Any copy of the SAME model resolves the database: the same repository and the same
model files (`config.json`, `tokenizer.json`, `model.safetensors`; the model identity
`model2vec/<repo>@<12 hex>` names them). So a new download from Hugging Face resolves a database
made with an earlier one, also when it names the revision differently (`main` or the commit it
resolved to) or carries another card or licence: the database's Store then takes the new copy
under its model's name. Another model of the repository (other weights: a newer commit, for
example) does not resolve it, since its vectors would not match; the database keeps waiting.

```bash
graphersal-server models add org/model --dir ./srv
graphersal-server db load acme --dir ./srv
```

**Verify finds a missing model blob.** A Store that lost a model's blob (a link removed by hand,
an older import) fails to load with `needs-model`. `db verify NAME` (or Verify on the Databases
tab) names it: "the embedding model org/model (blob f0ed7648) is missing", with the command that
adds it (`models add org/model` when `models/` holds it, else `models add SOURCE`). This is not
damage: the graph data is intact and no repair is needed. A plain database that is not loaded
becomes `needs-model` (marked in its `database.toml`), so adding the model resolves it as for an
import. The Settings tab shows the last verify and the missing model.

**A base cannot get a model later.** An import with `--role base` of a source naming a model
that neither it nor `models/` carries is refused. Add the model first and import again, or
import it as an ordinary database, add the model, then promote it.

## Give a database a model

A model in the shared models is not yet part of any database. Give a plain database one of
them (its Store gets the model in one commit; the blob is hard-linked to the shared copy, not
copied):

```bash
graphersal-server models attach acme org/model --dir ./srv
graphersal-server models attach acme org/model --default --dir ./srv   # ... and make it the default model
```

Or create a new database with it:

```bash
graphersal-server db create kb --model org/model --default-model org/model --dir ./srv
```

- REPO is the repository of a model `models list` shows; another is refused (`404`) and the
  refusal names the ones the shared models hold. Add it first ([Add a model](#add-a-model)).
- A **loaded** database takes the model through its open Store: its next queries can use it.
  An **unloaded** one is changed on disk without loading it.
- A model the database's Store holds already is not added again; `--default` still makes it the
  default.
- Refused for a layer (its base's models serve it), a base (frozen for good) and a read-only
  database (turn read-only off, add the model, turn it on again); also while the database is
  being loaded or unloaded. `db create` refuses `--model` for a layer or base before it builds
  anything, and a create that fails leaves no database.
- In the web UI: Databases tab, the row's "…" menu, "Add model…" (it lists the shared models the
  database's Store does not hold yet, with "Make it the default model"); the "New database"
  form's "Embedding models" picks models and a default for a new plain database.
- The admin API: `POST /api/v1/admin/databases/<name>/models` with `{"repo": "org/model",
  "default": true}`, and `models`/`default_model` in the body of `POST /api/v1/admin/databases`
  ([Admin API](../reference/admin_api.md#give-a-database-a-model)).

## The default model

A database's Store may hold several models; one of them can be its **default model**, the one
`embed(text)` and text queries use when they name no model. Without a default, `embed()` without
a name uses the built-in `hash-ngram/1`, and the load log says so ("... none is the default").
Make a model the default, or clear it:

```bash
graphersal-server models default acme org/model --dir ./srv
graphersal-server models default acme --none --dir ./srv
```

In the web UI: Databases tab, the row's "…" menu, "Default model…" (it lists the models the
database's Store holds; a Store without models offers "Add model…" instead, see [Give a database
a model](#give-a-database-a-model)). `db info acme` shows them and the default under "Store".

- MODEL is the repository of a model the database's Store holds; another is refused (`400`) and
  the refusal names the ones it holds. A model of the shared models it does not hold yet:
  `models attach acme org/model --default`.
- The change is one commit of the database's own Store, so it follows the Store's history
  (a rollback or a restored backup brings the earlier default back).
- A **loaded** database changes at once: its next queries use the new default. A model already
  loaded stays loaded; nothing is unloaded or loaded by the change. An **unloaded** database
  (also one that is `needs-model`) is changed on disk without loading it; it uses the new default
  from its next load.
- Refused for a layer (its base's models serve it, with the base's default), for a base (frozen
  for good) and for a read-only database (turn read-only off, set the default, turn it on
  again); also while the database is being loaded or unloaded.
- The admin API: `PUT /api/v1/admin/databases/<name>/default-model` with `{"model": "org/model"}`
  or `{"model": null}` ([Admin API](../reference/admin_api.md#the-default-model)).

## Remove a model

```bash
graphersal-server models remove org/model --dir ./srv
```

Refused while any database holds one of its blobs, waits for it, or names it in its Store's
catalog. The refusal names those databases.

## Backups and copies

- A database backup (`db backup`) carries the database's model blobs.
- A server backup with `--with-databases` carries every shared model blob.
- A copy of the whole directory keeps the hard links only with `rsync -aH`; `cp -r` or a zip
  copies each linked blob again (bigger, still correct).
