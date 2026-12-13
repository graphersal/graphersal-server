# Copy for crates.io (temporary)

`src/images/web-ui-databases.png` is a byte-for-byte copy of `/book/src/images/web-ui-databases.png`.
It exists only because the README of the PUBLISHED versions 0.5.0 and older uses a relative image
path, which crates.io resolves against `crates/graphersal-server/`. Since the next release the
README links are absolute, and this directory can be deleted (the crate's `include` list leaves
it out of the package).
