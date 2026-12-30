# Keeper

What a harness needs to keep a session: the native record and its private socket (`host.rs`), used by
Claude's Mod helper too, and the keeper of a program without a terminal (`keep.rs`). What differs from
harness to harness is asked through `host::Harness`, `keep::Launch` and `keep::Speaker`: never a
provider's name here, nor what one side alone would use.

- The program holds its pipes and outlives its keeper. Half a line written ends it.
- One keeper for each program, and never a program on a conversation another one has.
- Refuse what it can't do in a sentence; decline what nobody can answer.
- The next keeper starts from what the one before `noted`, before the program gets a line: ids and
  states, never words. A deploy hands over only while everything `rests`.
- The speaker chooses its first lines, for a new program and for one taken over: some may not be said
  twice. A conversation may be named only after the start (`Host::identity`).
- Nothing a speaker does blocks the loop: slow work goes off-thread and wakes it (`wake_fd`).
- What the program wrote to stderr is told only while its start is waited on, and kept in no file with a name.
