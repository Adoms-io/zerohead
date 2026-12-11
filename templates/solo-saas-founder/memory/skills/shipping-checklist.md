---
name: Shipping checklist
description: Pre-merge verification checklist before marking product engineering tasks done
when_to_use: When finishing an implementation task or preparing a release
triggers:
  - ship
  - release
  - mark done
  - pull request
applies_to: all
---

# Shipping Checklist

1. **Scope check:** Confirm the change solves the task without unrelated refactors.
2. **Tests & types:** Run the project's typechecker, linter, and relevant tests after the final edit.
3. **Edge cases:** Verify empty states, permission boundaries, and error paths.
4. **Memory update:** Update `knowledge/product.md` or `decisions/` if behavior or setup changed.
5. **Clear summary:** Report what changed, what was tested, and any follow-ups when marking the task done.
