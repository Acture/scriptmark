# ScriptMark

[![CI](https://img.shields.io/github/actions/workflow/status/Acture/scriptmark/ci.yml?label=CI)](https://github.com/Acture/scriptmark/actions)
[![Crates.io](https://img.shields.io/crates/v/scriptmark)](https://crates.io/crates/scriptmark)
[![License](https://img.shields.io/crates/l/scriptmark)](https://spdx.org/licenses/GPL-3.0-or-later.html)

Automated grading CLI for student programming assignments. Rust core and CLI with TOML test specifications.

## Repository layout

```text
src/
  core/               scriptmark-core: grading engine and input/record models
  cli/                scriptmark: CLI, Canvas, SQLite, TUI and presentation
examples/             Runnable teacher test bundles
notes/                Private project documentation submodule
```

Run Cargo commands from the repository root. The CLI depends on `scriptmark-core`;
the core has no CLI, network, database or terminal UI dependencies. Python 3.10 or newer
is still required to execute student submissions, teacher checkers and reference
solutions.
ScriptMark is distributed as a Rust CLI; it does not expose a Python package/API.

Student code and teacher code run in separate processes, each in the operating system's
sandbox: Seatbelt on macOS, Landlock and seccomp on Linux (5.13 or later, Landlock
enabled). Grading refuses where no sandbox can be applied; `--no-sandbox` grades without
one — on Windows, for now — and the results are marked unisolated.

## Documentation and checkout

Public documentation belongs in `docs/`. Private project documentation lives in
[Acture/obsidian-vault, branch `project/scriptmark`](https://github.com/Acture/obsidian-vault/tree/project/scriptmark),
mounted here as the `notes/` submodule. Start with
[the project index](https://github.com/Acture/obsidian-vault/blob/project/scriptmark/README.md)
or open `notes/README.md` locally. The teacher guide is
`notes/docs/test-bundles.md`; design records are under
`notes/docs/plans/`. Access to the notes repository is required to initialize it.
Building and using ScriptMark does not require access to private notes.

Daily work uses the latest `project/scriptmark` notes through Git's native submodule
commands. In a new clone, initialize the notes and attach their project branch:

```fish
git clone https://github.com/Acture/scriptmark.git
and cd scriptmark
and git submodule update --init --remote --no-single-branch -- notes
and git -C notes switch project/scriptmark
```

At the start of each work session, after pulling code changes, and before reading or
editing an existing notes checkout, update it from the project branch:

```fish
git -C notes -c fetch.prune=false -c fetch.pruneTags=false fetch --no-tags origin refs/heads/project/scriptmark:refs/remotes/origin/project/scriptmark
and test (git -C notes status --porcelain | count) -eq 0
and git -C notes merge-base --is-ancestor HEAD origin/project/scriptmark
and git -C notes switch project/scriptmark
and git -C notes merge-base --is-ancestor HEAD origin/project/scriptmark
and git -C notes merge --ff-only origin/project/scriptmark
```

The explicit fetch also works with a single-branch notes clone. The checks before
and after switching preserve unpublished work both at the current HEAD and on an
existing local project branch. A failed command stops the sequence: inspect
`git -C notes status` and `git -C notes log --oneline origin/project/scriptmark..HEAD`,
then preserve and reconcile local edits, unpushed commits or divergence. Do not skip
the checks or reset the notes. If fetching fails, the checkout is not confirmed current.

Git still records a concrete submodule commit in each code commit. That is a saved
checkpoint, not the daily reading policy; newer notes normally make `git status` show
`notes` as changed. Include that updated reference in the next code commit:

```fish
git diff --submodule=log -- notes
git add notes
git commit -m "docs: update ScriptMark notes"
git push
```

Before the first documentation push in a clone, install the trusted boundary checker
from the notes repository's `master`. Repeat this when its submission tooling changes:

```fish
git -C notes -c fetch.prune=false -c fetch.pruneTags=false fetch --no-tags origin refs/heads/master:refs/remotes/origin/master
and set notes_common_gitdir (git -C notes rev-parse --path-format=absolute --git-common-dir)
and git -C notes show origin/master:.github/scripts/install_push_hook.py > "$notes_common_gitdir/install_push_hook.py"
and python3 "$notes_common_gitdir/install_push_hook.py" --repo notes --source-ref origin/master
```

To edit documentation, complete the update sequence above first, then publish the
notes before the parent reference:

```fish
# Edit project documents directly in notes/; stage the specific files changed.
git -C notes diff
git -C notes add README.md
git -C notes commit -m "docs(scriptmark): describe the change"
set notes_common_gitdir (git -C notes rev-parse --path-format=absolute --git-common-dir)
python3 "$notes_common_gitdir/hooks/notes-boundary/submit_project.py" --repo notes
and git add notes
and git commit -m "docs: update ScriptMark notes"
and git push
```

The submission helper runs the required remote boundary check and pushes the checked
commit. A direct push of an unchecked commit is rejected. The notes repository's
[project instructions](https://github.com/Acture/obsidian-vault/blob/master/项目接入.md)
own this workflow.

Push the notes successfully **before** updating the code repository's gitlink. If a
fast-forward fails, resolve the divergence while preserving both versions. Do not
force-push or discard notes. Runtime code, examples and artifacts stay in this repository;
documentation edits belong on the notes branch.

Only when explicitly reproducing an older code revision, restore its recorded notes
with `git submodule update --init --checkout -- notes` from a clean notes checkout.
Ordinary `git clone --recurse-submodules` uses that recorded checkpoint too; run the
update sequence above afterwards for current notes. Git has no floating gitlink that
advances by itself. Shared notes tooling and its maintenance belong to the notes
repository; ScriptMark does not carry its own synchronization script.

## Installation

```bash
cargo install scriptmark
```

## Quick Start

Write a TOML test spec, point ScriptMark at student submissions:

```bash
scriptmark grade submissions/ -t tests/
```

```
┌─────────┬─────────────┬──────────┬─────────────────┬───────┬─────┬───────┬───────┐
│ Student ┆ ID          ┆ State    ┆ Reason          ┆ Score ┆ Raw ┆ Grade ┆ Cases │
╞═════════╪═════════════╪══════════╪═════════════════╪═══════╪═════╪═══════╪═══════╡
│ Alice   ┆ 20000000001 ┆ GRADED   ┆                 ┆ 10/10 ┆ 100 ┆   100 ┆ 12/12 │
│ Bob     ┆ 20000000002 ┆ GRADED   ┆                 ┆  7/10 ┆  70 ┆    70 ┆  9/12 │
│ Carol   ┆ 20000000003 ┆ WITHHELD ┆ not_submitted   ┆     - ┆   - ┆     - ┆   0/0 │
└─────────┴─────────────┴──────────┴─────────────────┴───────┴─────┴───────┴───────┘
```

Each test spec is a grading item, worth its declared points however many cases it runs.
A teacher's or the machine's failure withholds a grade — shown as `-` with a reason, and
never pushed — instead of scoring it as 0.

83 students graded in under 2 seconds on an M1 Mac.

## CLI Usage

```bash
# Grade with roster and database storage; points and any curve come from assignment.toml
scriptmark grade submissions/ -t tests/ -r roster.csv --db grades.db -a archive/

# Run tests only: the grading record's evidence, with no score revision yet
scriptmark run submissions/ -t tests/ -o output/results.json

# Score saved evidence under assignment.toml as it is now, without running anything:
# a `run` record gets revision 1, a graded one its next. Edit points or the curve and
# rescore again; earlier revisions are kept, and whose grade changed is shown. Changed
# specs, teacher files, submissions or [matching] rules are refused: grade again.
scriptmark rescore output/results.json

# Grade afresh over a record that holds rescored revisions, discarding them
scriptmark grade submissions/ -t tests/ --force

# Read the latest revision, or any other with --revision N
scriptmark summarize output/results.json --revision 1
scriptmark export output/results.json -o grades.csv
# CSV prefixes formula-like text data cells. The workbook keeps the original
# strings: 学号 as text, scores as numbers, and sheets for the items, the cases behind
# each grade and the record and revision they came from.
scriptmark export output/results.json -o grades.xlsx
scriptmark db save output/results.json --revision 1 --db grades.db

# Preview student/file/function matching; edit assignment.toml to resolve candidates
scriptmark match submissions/ -t tests/ -o output/matches.json

# Inputs and oracle answers are frozen beside the results (output/results.cases.json);
# grade late submissions on the same tests and answers, into results of their own
scriptmark grade late/ -t tests/ --replay output/results.cases.json -o output/late.json

# Detect plagiarism
scriptmark similarity submissions/ --threshold 0.8

# Generate HTML report
scriptmark report output/results.json -o report.html

# Canvas LMS: find a course, fetch an assignment, grade it offline, push grades back
export CANVAS_TOKEN=... CANVAS_URL=https://canvas.university.edu
scriptmark canvas courses
scriptmark canvas assignments --course-id 12345
scriptmark canvas fetch --course-id 12345 --assignment-id 67890 -o canvas/hw1
scriptmark grade --canvas canvas/hw1 -t tests/
# pushes the record's only revision; name one with --revision N once it holds several
scriptmark grades-push --course-id 12345 --assignment-id 67890 output/results.json

# Or just pull the roster
scriptmark roster-pull --course-id 12345

# Browse results interactively
scriptmark tui grades.db
```

For an offline Canvas bundle, `grade`, `run` and `match` accept an optional
`--roster` CSV/XLSX with the default table layout. This supplements Canvas enrollment:
Canvas identities and membership take priority over matching spreadsheet rows;
supplied-only rows remain visible with `NotEnrolled` diagnostics. Local assignment
`[input]` settings cannot be mixed with Canvas. The record saves the explicit roster
path for `rescore`, and export Info shows it; old records without that path still read
unchanged. This does not change the local-source `evidence.inputs.resolved` contract.

Stored attachment paths must resolve to files inside the declared Canvas bundle,
including through directory or file symlinks, before loading or archive expansion.
Manifest paths retain the fetch writer's absolute/working-directory-relative meaning.
Keep the bundle stable while a command runs; these checks do not lock it against
concurrent filesystem changes. Write matching previews outside the input bundle:
`--force` never permits overwriting its files or their symlink/hardlink aliases.

## TOML Test Specs

### Local input configuration

`grade`, `run` and `match` can read submission paths and a CSV/XLSX roster from
`assignment.toml`. Configured paths are relative to that file. See the
[runnable local-import example](examples/bundles/local_import/README.md).

```toml
[input]
submissions = ["submissions"]

[input.roster]
path = "roster.xlsx"
sheet = "学生"
header_row = 2

[input.roster.columns]
student_id = "学号"
name = "姓名"
# canvas_user_id = "Canvas ID"  # optional; distinct from the student number
```

`.xlsx` and `.xlsm` are read as workbooks; `.xls`/`.ods` must be saved as one of
those first, and any other file is read as CSV (omit `sheet`). Header rows and numeric
column selectors start at 1; a column selector can also be an exact heading. Without a
mapping, the default layout is `name,student_id` or
`name,unused,student_id[,canvas_user_id]`. XLSX student IDs must be text cells; numeric
cells are rejected because their original leading zeros cannot be established. Workbook
files with several sheets need `sheet`. Blank rows are skipped; a table with no usable
student row below the header is refused rather than graded as an empty class.

For an explicit class and file list, replace `[input]`/`[input.roster]` with:

```toml
[[input.students]]
student_id = "00123"
name = "张三"
files = ["handins/answer.py"]  # individual files or archives; [] means no submission
```

An explicit list cannot be combined with a roster table or submission directory.
It uses the same ownership and item matching component. A file named explicitly, in
the list or as a CLI path, is never skipped as noise (`.*`, `__*`), and student rules
see only its file name, never the directories above it. Invalid identities/paths
stop grading and remain visible in `match` diagnostics. An identical repeated roster
row is reported at each repeat and merged; conflicting rows are refused. CLI submission
paths and `--roster` override configured paths in table mode. To use only configured
sources:

```fish
scriptmark match -t tests/ --assignment assignment.toml
scriptmark grade -t tests/ --assignment assignment.toml
scriptmark export output/results.json -o grades.xlsx
```

`summarize --roster` and `db import-roster` read a table with the default layout, or
with the `[input.roster]` layout of `--assignment`, which also supplies the path when
no roster file is given. A roster with errors is refused there as in grading:

```fish
scriptmark summarize output/results.json --assignment assignment.toml
scriptmark db import-roster --assignment assignment.toml --db grades.db
```

### Test definitions

Teachers can configure student ownership, item file patterns, function aliases and
per-student overrides in `assignment.toml`. Preview decisions and candidates with
`scriptmark match`; unresolved conflicts withhold grades. See
[matching rules](https://github.com/Acture/obsidian-vault/blob/project/scriptmark/docs/matching.md).

```toml
[meta]
name = "find_max"
file = "lab5.py"
function = "find_max"
language = "python"
allowed_imports = ["numpy"]  # optional: extra packages beyond safe stdlib

[[cases]]
name = "basic"
args = [[3, 1, 5, 2]]
expect = 5

[[cases]]
name = "negative"
args = [[-3, -1, -5]]
expect = -1

[[cases]]
name = "random inputs"
[cases.parametrize.args]             # one line per parameter, in call order
nums = "list(int(-100, 100), 5, 20)"
[cases.parametrize]
samples = [[[7]], [[0, 0, 0]]]        # inputs always run, like fixed args
[cases.parametrize.random]
count = 20
seed = 42                             # omit for 0; "random" draws one and records it
[cases.parametrize.oracle]
rhai = "nums.sort(); nums[nums.len() - 1]"
```

A fixed or generated case can instead use an independent teacher implementation:

```toml
[[cases]]
name = "reference answer"
args = [[3, 1, 5, 2]]
[cases.oracle]
reference = "solutions.py"
function = "expected_max"
```

Reference answers are computed before grading and frozen for reuse. `--replay` verifies
their sources and configuration, then reuses the answers without recomputing them.
References can also supply declared exceptions, stdout and text files; see the
[reference bundle](examples/bundles/reference_oracle) and
[answer contract](https://github.com/Acture/obsidian-vault/blob/project/scriptmark/docs/test-bundles.md#reference-implementations).

Every case runs in its own process and working directory. When state should carry over —
an object built once and driven step by step — say so with a scenario:

```toml
[[scenarios]]
name = "ada's account"

[[scenarios.setup]]
id = "acct"
function = "Account"
args = ["ada", 100]

[[scenarios.steps]]
name = "deposit"
method = "deposit"
object = "acct"
args = [50]
expect = 150

[[scenarios.steps]]
name = "balance kept"
attribute = "balance"
object = "acct"
expect = 150
```

Anything a bundle cannot honour — an unknown field, a checker that does not exist, a
case with nothing to judge — is refused before a single student runs. Every failure says
whose it is: the student's, the teacher's, or the machine's. See
[the teacher guide](https://github.com/Acture/obsidian-vault/blob/project/scriptmark/docs/test-bundles.md) for the full contract, and
[examples/bundles](examples/bundles) for a pure function, a shared object and file I/O.

### Scoring

`assignment.toml` beside the tests directory says what each item is worth and how a
grade is reached. Every field has a default; without the file, each spec is an item worth
1 point and the grade is `score / max × 100`.

```toml
[assignment]
name = "lab5"

[grading]
missing = "withheld"       # or "zero": a student who submitted nothing
missing_file = "withheld"  # or "zero": a submission without an item's file
scale = 100
decimals = 2
# curve = { kind = "template", name = "sqrt", lower = 60, upper = 100 }  # shown beside the raw grade
# lint_points = 1           # lint counts only when given points

[[items]]
id = "find_max"            # a spec's [meta] name
points = 3
aggregation = "proportional"  # points × pass rate; or "all_or_nothing"
```

See [the scoring contract](https://github.com/Acture/obsidian-vault/blob/project/scriptmark/docs/test-bundles.md#scoring) for every rule.

### Checkers

| Checker | Usage |
|---------|-------|
| `exact` (default) | `expect = 42` |
| `approx` | `check = { builtin = "approx", tolerance = 0.01 }` with `expect` |
| `text` | Normalized multiline comparison |
| `sorted` / `set_eq` / `contains` | Collection checks |
| Rhai expression | `check = { rhai = "result != () && result > 0" }` |
| Python script | `check = { python = "verifiers/check.py" }` |
| Teacher function | `check = { function = "is_valid" }`, run on the returned value |
| Output and files | `expected_stdout = "..."`, `expect_files = { "out.txt" = "..." }` |

## Features

- **Custom test engine** -- subprocess execution, no pytest dependency
- **Sandboxed units** -- every case runs as a teacher process and a student process, each in the OS sandbox: the student's reads only its own directory, with no network, no new programs and no signals to others; the teacher's reads the bundle but not other students' work or your environment. Resource limits, a memory watch and per-call deadlines contain accidents; built for introductory courses, not against a student attacking the grader ([details](https://github.com/Acture/obsidian-vault/blob/project/scriptmark/docs/test-bundles.md#what-grading-does-not-defend-against))
- **Parallel** -- tokio orchestrator, grades 80+ students in seconds
- **Parametrize + oracle** -- random inputs with teacher reference implementations
- **Per-item scoring** -- declared points and aggregation; zero and withheld kept apart in every export
- **Grade sheets** -- one row per student as CSV or XLSX from one table, naming the
  assignment, revision and evidence they came from. CSV prefixes formula-like text
  data cells; XLSX keeps the original text. Dynamic headers from teacher configuration
  are trusted and bypass the CSV guard. Consumers must parse CSV quoting and embedded
  newlines correctly; the guard does not guarantee safety for arbitrary consumers
- **Canvas LMS** -- roster pull, grades push
- **Similarity detection** -- style + structural code comparison
- **TUI + HTML reports** -- interactive browser and standalone dashboards
- **SQLite** -- persist grading history across sessions

## License

[GPL-3.0-or-later](https://spdx.org/licenses/GPL-3.0-or-later.html)
