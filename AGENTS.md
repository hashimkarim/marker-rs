# Working on marker-rs

- Read [docs/PORT.md](docs/PORT.md) first. It is the contract; update its
  status table as part of each change that moves it.
- The Python reference is the specification. Where Rust and Python differ,
  Python is right, unless the difference is recorded in docs/PORT.md under
  "Deliberate differences" with a reason.
- Never mark a component done from reading code. Name the command that
  compared it with Python and its result.
- Never weaken, skip or loosen a comparison to get it green.
- Commit small and push to main often. No AI attribution in commits.
- Large data (models, corpora, reference outputs, Python environments) stays
  out of the repo, in `$MARKER_RS_DATA`. `source env.sh` sets it and puts
  Cargo's files, caches and temporary files there too. Set it first if the
  default is not a folder of yours.
- The machine may be shared: run heavy work under `nice`, look at the free
  memory and disk space first, and stop or delete nothing that this project did
  not create.
