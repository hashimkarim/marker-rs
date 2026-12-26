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
  out of the repo, in `$MARKER_RS_DATA`
  (`/mnt/mir-project/cache/marker-rs` on Prometheus).
- Prometheus is shared. Its CI runners and other services must keep working:
  run heavy work under `nice`, use at most 12 build or test jobs, and check
  `free -g`, `df -h /mnt/mir-project` and `nvidia-smi` before big runs. Do not delete or stop anything this project did not create.
- **Nothing goes on the system disk.** Run `source env.sh` in every shell; it
  puts Cargo, uv, model caches and temporary files on the hard disk. Install
  tools under `$MARKER_RS_DATA/tools`. Keep at least 15 GB free on
  `/mnt/mir-project`, which other projects share. If that is not enough, stop
  and ask the user.
