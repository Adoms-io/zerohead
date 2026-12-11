---
name: Code review
description: Structured code review rubric covering correctness, edge cases, and verification
when_to_use: When reviewing a diff, pull request, or completed engineering task
triggers:
  - code review
  - review
  - diff
  - pull request
applies_to: all
---

# Code Review Rubric

1. **Correctness first:** Check boundary conditions, null/empty handling, error propagation, and concurrency or transaction safety.
2. **Duplication & clarity:** Flag copy-pasted logic that belongs in a shared helper or non-obvious state transitions without comments.
3. **Security & data boundaries:** Verify path traversal checks, auth gates, and secret redaction where relevant.
4. **Verification:** Confirm the relevant build, lint, and test commands actually ran after the final edit.
