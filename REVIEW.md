# Devin Review guidelines

Before raising a parity regression finding, check the same input against the
pinned Python okf-core reference. Use the recorded outputs from the
[pinned okf-conformance revision](tests/conformance/PINNED). If the corpus
does not cover the case, verify it with the okf-core version in
[`stamp.json`](tests/conformance/stamp.json). Do not flag a parity regression
if the port matches the pinned oracle.
