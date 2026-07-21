# T37 — Cover channel-service invariants

**Status:** complete

**Depends on:** T17–T22

## Goal

Prove service transactions apply the delivery model before post-commit work.

## Scope

- Test unmentioned local posts fan out to every invited session.
- Test addressed metadata—not visible text—creates reply obligation.
- Test invite, direct-message creation, and deactivation produce the correct
  join/leave delivery recipients.
- Test no durable UI event or runtime wake occurs before transaction commit.

## Acceptance criteria

- Service tests assert committed transaction state and collected post-commit
  changes.
- Direct-message availability and implicit-address behavior remain covered.

## Implementation note

Completed on 2026-07-21. Focused channel-service coverage verifies delivery
fan-out, addressed metadata, membership activity, and post-commit publication
boundaries.
