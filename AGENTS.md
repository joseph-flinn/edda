# edda

This is a custom database migrator that supports evolutionary database design,
written in Rust.


---


## Documentation

The ./docs folder holds the project documentation. Each holds a yaml
frontmatter that may include:
- **description**: The topic and description of the file, including how to
  use it.
- **extra-instructions:** Any instructions or tips specific to that file.


## Boundaries & Guardrails

0. This file is to be kept lightwieght. Agents are not allowed to edit
   any AGENTS.md files
1. **Definition of Done**: All tests and checks must fully pass before
   considering a task complete. See [Verification & Testing] for more
   information.
2. Write concise, idiomatic code. Prefer clear function/variable names and
   shallow nesting over explanatory comments.
3. Only write comments to explain non-obvious invariants, edge-case
   constraints, or why a workaround exists. Never comment obvious steps,
   restate the prompt, or add long tutorial blocks.
4. Unit tests live in the code they test (in the same file)
5. Integration tests live in `./tests`


## Commands

```
cargo run   # runs the local dev compilation of the app
cargo test  # runs the entire test suite
```


## Verification & Testing

- `cargo test` is the main source of verification for the application


## Conventions

- 
