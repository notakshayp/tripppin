Vendored sessionlockev 0.19.1 from the locked crates.io archive, SHA-256
a50dd03affe5176bca3e763ebfc3b68f423e0096b4c1c6662d598b103b64c3be.
Upstream is https://github.com/waycrate/exwlshelleventloop, MIT.
The sole source change replaces the ignored ExtSessionLockV1 events with
a one-time application callback. Recheck this patch on dependency upgrades.
