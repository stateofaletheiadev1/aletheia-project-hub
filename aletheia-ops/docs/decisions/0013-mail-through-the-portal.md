# ADR 0013: The workbench sends its letters through aletheiagov.org

- Status: Accepted (owner, 11 December 2026)
- Date: 2026-12-11

## Context

The workbench had no mail account. Invitations showed "Email is not configured" and handed the
official a link to pass on by hand, and nothing else that happened in the workbench reached
anyone's inbox. aletheiagov.org and stateofaletheia.org already send mail from the State's
domain. The owner wants every action that concerns someone to reach them by email.

## Decision

- The workbench holds no mail credentials. It sends a structured letter (recipient, subject,
  paragraphs, details, one button) to `POST /api/mail` on aletheiagov.org, signed with the
  publication key it already uses (ADR 0003). aletheiagov.org renders the house letter and sends
  it. It accepts only the signed key, an https button, a bounded letter, 300 letters an hour, and
  records each send in its own audit register.
- Letters follow the audit register. A dispatcher reads events after a stored cursor
  (`counters.mail.audit_seq`), writes the letters each one calls for, and moves the cursor on.
  It runs after each workbench request (`after()`) and in the daily job, holds a 60-second lease
  so two runs never overlap, and starts from the end of the register, so history is never mailed.
  An event whose letters could not be sent because the relay was unreachable is tried again on
  the next run.
- Invitations are sent at once, while the official waits, so the form can say whether the letter
  went. If it did not, the link is shown as before.
- Letters go to: an invited person; the inviter, when the invitation is accepted; an official whose
  roles change, or whose account is suspended, reinstated or closed; someone whose invitation is
  withdrawn; the confirming administrators when a privileged change waits for them; the proposer
  when it is decided; an official whose password, two-step sign-in or lock state changes, or whose
  session another official ends; the next officials in a record's workflow; and an author, at
  each decision on their record.
- No letter for: drafts saved, preferences, the official's own sign-ins and sign-outs, notes.
  No letter carries a password, a code or restricted content; record letters give the title and
  reference and link to the workbench.

## Consequences

- One mail account to keep (aletheiagov.org's). If it is down, letters wait; nothing is lost.
- A letter is only as current as the register: an event recorded is a letter sent, once.
