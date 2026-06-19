# space-explorer — working conventions

## Project documentation model

This repo keeps two living documents with distinct jobs:

- **`README.md` = current state.** What the project *is* right now: vision, constraints,
  the chosen architecture, and the current roadmap. No history, no rejected paths — just
  where things stand. If a decision is reversed, the README simply reflects the new state.
- **`LOG.md` = thinking traces.** The *why* behind the current state: exploration,
  alternatives considered and rejected, research findings, and decision rationale, in
  dated entries (newest first). This is the project's memory of how it got here.

**Both must be updated with every commit.** When a commit changes direction or adds
research, update the README to the new current state *and* append/update a LOG entry
explaining the reasoning. A commit that touches the project without updating both is
incomplete.
