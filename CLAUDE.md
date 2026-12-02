# astrolabe — working conventions

## How we work: experience → abstraction → experiment

We work in a loop. **Experience** (using the thing; noticing what feels right or wrong)
→ **abstraction** (naming the principle behind the feeling) → **experiment** (changing the
design to test the principle) → back to **experience**. Each pass should move us toward a
*reflective equilibrium* among three layers: our **principles**, the **design**, and our
**habits**.

The point of equilibrium is that no layer is privileged. When experience and principle
conflict, don't just patch the design — ask *which layer should give*. Sometimes we revise
a **principle** (it was wrong or too broad), sometimes the **design** (it failed to honor a
principle we still hold), sometimes our **habits** (the principle and design were fine; we
were using them wrong). Coherence across all three is the target, and it's something we
sustain, not reach once.

## Finishing a change

**Reinstall as the last step of every change** – `mise run install` (release build into
`~/.local/bin`), so Wolfgang can test straight away. A running window keeps the old build until
he restarts it; say so.

## Project documentation model

Living documents with distinct jobs (CONTRIBUTING.md lists them for contributors too):

- **`README.md` = the overview for users.** What Astrolabe is, its features in brief,
  requirements, install, essential usage. No history, no internals beyond a pointer.
- **`FEATURES.md` = current behaviour, in detail.** How every feature behaves now, by area.
  No history, no rejected paths — if a decision is reversed, it simply reflects the new state.
- **`DESIGN.md` = principles & the architecture they shape.** The durable abstractions
  arrived at through the loop above — the *why it's shaped this way* at the principle level.
  Revisable, but not chronological. This is the "abstraction" artifact of the process.
- **`LOG.md` = thinking traces.** The dated *why* behind each change: exploration,
  alternatives considered and rejected, research, and rationale (newest first). The
  project's memory of how it got here — including *which layer gave* when a principle moved.
- **`CONTRIBUTING.md`** (build, tests, code layout, releases) and **`BACKLOG.md`** (open work).

**LOG must be updated with every commit, and FEATURES with every change in behaviour**;
README when the overview, requirements, install or essential keys change. Update `DESIGN.md`
whenever a commit changes or adds a principle (and note in `LOG.md` what moved and why). A
commit that touches the project without keeping these in sync is incomplete.
