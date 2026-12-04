# FORMAT=1 compatibility fixture

`record-format1-before-resolved.json` was written by `scriptmark run` from
commit `aa6270b6e8b5b57078792f8c3000e6aed32075d0`, whose record writer predates
`Inputs.resolved`. The exact JSON and evidence digest are preserved; the test
must not regenerate the expected digest through the implementation it tests.

The Linux fixture used one `001_work.py` submission defining `double(x)` as
`x * 2`, with a single case (`args = [2]`, `expect = 4`). It was captured by
`scriptmark run submissions -t tests -o record.json` in the recorded directory.
Absolute paths and timing are inert evidence: the compatibility test loads and
scores the saved observations without reading those paths or executing Python.
