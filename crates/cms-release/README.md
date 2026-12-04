# cms-release

Release artifacts (E10-01, `docs/ops/releases.md` §2): `assemble` builds
`data/releases/<sha>/` from build outputs, `seal` signs it with the deployer
key, and `verify` checks every file hash and the signature before anything is
loaded.
