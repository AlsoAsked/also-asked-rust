# Security policy

## Reporting a vulnerability

Please report a security problem privately, not in a public issue. Either:

- email <service@alsoasked.com>, or
- use GitHub's private vulnerability reporting, where the repository has it turned on (the "Report a vulnerability"
  button on the repository's Security tab).

Tell us what you found, how to reproduce it, and which version or commit it affects.

## What happens next

- We acknowledge your report within 3 working days.
- We send you our assessment within 10 working days.
- We aim to fix the problem and disclose it within 90 days of your report, and we agree the disclosure date with you.

## Supported versions

Only the latest major version gets fixes. This SDK targets the AlsoAsked API v1.1; version 1.0.0 is the first release.

The MSRV, Rust 1.88 today, rises only in a minor release, and never to a Rust release less than six months old.

## Verifying a release

Releases are published to crates.io. The first upload is made by the owner; later releases use crates.io trusted
publishing. Compare the `.crate` download's SHA-256 checksum with the one crates.io lists for the version.
