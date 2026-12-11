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

Only the latest major version gets fixes. This SDK targets the AlsoAsked API v1.1. Nothing is released yet, and names
may change before 1.0.0.

The MSRV, Rust 1.88 today, rises only in a minor release, and never to a Rust release less than six months old.

## Verifying a release

Nothing is released yet. Releases will carry a GitHub artifact attestation of the `.crate`, checked with
`gh attestation verify` (gh 2.102.0 or later). Builds run on AlsoAsked's own runners, so `--deny-self-hosted-runners`
rejects them.
