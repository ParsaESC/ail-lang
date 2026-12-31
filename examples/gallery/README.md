# AIL examples gallery

Small, verified programs. From the repo root, with `ailc-rs` built
(`sh ailc-rs/build.sh`):

| File | Shows | Run | Expected |
|---|---|---|---|
| `01_hello.ail` | printing, metrics | `ailc-rs run examples/gallery/01_hello.ail` | `Hello from AIL!` / `answer: 42` |
| `02_cli_args.ail` | CLI args (`@env`) | `ailc-rs run examples/gallery/02_cli_args.ail -- Parsa` | `Parsa` / `args: 2` |
| `03_file_io.ail` | file IO with checked `@fs` effect | `ailc-rs run examples/gallery/03_file_io.ail` | `words: 6` |
| `04_data.ail` | loops, mutable state | `ailc-rs run examples/gallery/04_data.ail` | `sum_1_to_100: 5050` |
| `05_contracts.ail` | `@pre`/`@post` contracts, `@prop` | `ailc-rs run examples/gallery/05_contracts.ail` | `doubled: 42` |
| `06_strings.ail` | string helpers | `ailc-rs run examples/gallery/06_strings.ail` | `bytes: 24` / `words: 3` |
| `07_errors.ail` | defensive error handling | `ailc-rs run examples/gallery/07_errors.ail` | `safe_div: 0` / `div: 5` |
| `08_tests.ail` | `@test` + `@prop` | `ailc-rs test examples/gallery/08_tests.ail` | `2 passed; 0 failed` |

Try the check-only versions in the browser:
<https://parsaesc.github.io/ail-lang/>
