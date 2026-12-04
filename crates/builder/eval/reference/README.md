# Reference solutions

What a correct answer to some eval tasks looks like, as files over the base
site. `crates/builder/tests/eval.rs` builds each one and checks that the
task's hidden tests pass on it, and fail on the base (or the task's seeded
bug), so a task never asks for something the hidden tests can't see. The
agent never sees these.
