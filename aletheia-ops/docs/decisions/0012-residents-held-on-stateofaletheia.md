# ADR 0012: Residents are held on stateofaletheia.org, and read and acted on from the workbench

- Status: Accepted (owner, 11 December 2026)
- Date: 2026-12-11

## Context

People register their interest as founding members, and apply for e-residency or citizenship, on
stateofaletheia.org. Until now nobody could see the registrations without going into the
database, and applications were decided only in that site's officer console. The owner wants to
see everyone in the workbench, follow each person up, and approve or reject applications there.

## Decision

- Registrations and applications stay where they are, on stateofaletheia.org, sealed per person.
  The workbench keeps no copy, as with job applications (ADR 0011).
- stateofaletheia.org gains signed routes under `/api/ops`: list and open registrations; change a
  registration's status, add a note, send a letter, erase on request; list applications; approve
  or reject one. The signature is the one used with aletheiagov.org (ADR 0003), with its own key
  pair (`RESIDENTS_HMAC_*` here, `OPS_HMAC_KEYS` there), so a key for one site opens nothing on
  the other.
- Registration statuses: New, Contacted, Invited to apply, Applied, Not interested. Older records
  without a status read as New. A first letter moves New to Contacted. Every change carries the
  revision the official saw; a stale one is refused.
- Notes about a person are sealed under that person's key, so erasure destroys them too. Letters
  are sent from the State's address in the house letter, signed with the official's name, replies
  to info@; only the subject is kept.
- An approval or rejection from the workbench has the same effects as in the officer console:
  the applicant is told, an e-residency approval issues the certificate, a citizenship approval
  waits for the oath. A rejection must give the reason, which the applicant reads.
- Each request names the official. stateofaletheia.org records every read and change in its
  audit trail as `ops:<official id>` (never a name); the workbench records each change in its own
  chain. Permissions `resident.read` and `resident.update`, held by founders and government
  administrators.
- Registrations record the campaign tag of the link a person arrived by (`?src=`, `utm_campaign`
  or `utm_source`), so the workbench shows which advertisement brought them. The founding team is
  emailed when an application is submitted, as it already was for each registration.

## Consequences

If stateofaletheia.org cannot be reached, the Residents pages say so and show nothing rather than
an old copy. The residents key can read applicants' personal data and approve applications, so it
is as sensitive as that data; it is held only in the two sites' environment settings.
