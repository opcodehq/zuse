### Changed

- Zuse's own agent: when you come back to a long chat after a break, older tool output is no longer sent to the model in full. The next message is cheaper and faster, everything you and the agent said stays, and the agent can still open the full output.
- Zuse's own agent uses fewer tokens for every command it runs: it reads the exit code and the output instead of a long technical record, no longer gets a second message that a command it waited for has ended, and gets only the new output while it waits for a long command.
