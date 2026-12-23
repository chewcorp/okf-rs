# Devin Review guidelines

Before raising a parity regression finding, check the same input against the
pinned Python okf-core reference. Use the recorded outputs from the
[pinned okf-conformance revision](tests/conformance/PINNED). If the corpus
does not cover the case, verify it with the okf-core version in
[`stamp.json`](tests/conformance/stamp.json).

Before raising any behavioural finding on code that ports okf-core, check the
same input against the pinned oracle as above. If okf-core behaves the same
way, do not raise it as a bug; at most note it as shared upstream behaviour.
