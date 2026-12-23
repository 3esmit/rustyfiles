# Velopack 1.2.161, vendored with three changes

This is the `velopack` crate 1.2.161 from crates.io (MIT, https://github.com/velopack/velopack), used through
`[patch.crates-io]` in the workspace's Cargo.toml.

The one change, in `src/download.rs` (`get_download_agent`): the HTTP agent verifies servers with ureq's platform verifier,
that is Windows' own certificate store and policy, instead of only the roots built into the program (webpki). Behind a proxy,
a filter or a company network that adds its own root certificate to Windows, the update check failed with "invalid peer
certificate: UnknownIssuer" (rustyfiles issue 121). `Cargo.toml` turns on ureq's `platform-verifier` feature for it.

To move to a newer Velopack: copy the new crate here and make the same changes again (or drop this folder and the patch line
if Velopack lets the TLS roots be chosen by then).

The second change, in `src/manager.rs` (`download_and_apply_delta_updates`): each delta package's download progress is
passed on into the overall progress (0-70 %) instead of `None`. A single delta showed 0 % until it had arrived, minutes on a slow
line (a Discord report: "stuck at 0% for ~10 minutes, then suddenly ready").

The third change is also in `src/download.rs`. Requests say rustyfiles in the User-Agent header. A refused answer keeps the reason from its body instead of showing only the status code (rustyfiles issue 2240).

The fourth change (2026-12-19): the `zip` crate is 9.x here instead of 8.6 (`Cargo.toml`), so that the program has one `zip`
and the advisories RustSec lists for 8.6.0 (RUSTSEC-2026-0367 to 0369, 0429, 0545 to 0548) are gone from the tree. They are
about `extract()`, the stream reader and old codecs, none of which this crate calls (it opens entries by index), so nothing
was reachable; the point is one version to watch. In zip 9 an entry's `name()` is a `Result`: the three places in
`src/bundle.rs` that read a name pass an entry with an unreadable name over (`find_zip_file`, `extract_stubs_to_dir`) or give
the error on (`get_file_names`). `bundle::a_release_package_is_read_whole` (ignored; `RF_TEST_NUPKG=<a -full.nupkg>`, run
with `cargo test --lib -- --ignored` in this folder) reads a real package whole: 14 entries and 169,318,092 bytes of
rustyfiles-1.3.1-local.9, the same with 8.6.0 and with 9.
`manager::an_update_from_a_local_feed` (ignored, added with the zip change) takes an update the way rustyfiles' own code does,
from a local folder feed into a scratch install: check, download (by delta through `Update.exe patch`, or whole), the new
`Update.exe` taken out of the package, and the update found as the one waiting for the restart. Run on 2026-12-19 from
1.3.1-local.9 to 1.3.1-local.10 with zip 9.9.0: both ways pass, and the package rebuilt from the delta has all 14 entries
(169,239,758 bytes) equal to the full package's. How to run it is in the test's comment.

**Preparing step reported (rustyfiles issue 3319, PR 3345).** `manager::download_updates` sends `PROGRESS_PREPARING` (-1) on the
progress channel where it used to send a fixed 70 when the delta packages have arrived and the full package is being built from
them, so the update card can say "Preparing…" instead of leaving the last percent standing. The delta percent also counts the
package just finished (`i + 1`), so the bar no longer lags one package behind.
