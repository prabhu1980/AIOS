# AIOS 3.8g engineering package

The [build archive](AIOS-38g-build.zip) contains normal and diagnostic UEFI images for QEMU x86-64 and AArch64, a complete source bundle, the embedded page manifest and the allocator proof with its Lean output. Verify [SHA256SUMS](SHA256SUMS) before use. The extracted archive contains separate SHA-256 values for each file.

The build input is `ad0f96ece03e187d50a6ff3fccc61be582a6a319`. The ZIP is byte-for-byte identical to the one in local package commit `68548a72e3ba6fd2a6635b7ffa219d5dc42c94bf`. It contains `AIOS-38g.bundle` with the complete original history through the build input. The extracted bundle and allocator proof were checked locally.

**Distribution branch** — The source files match the original build input except for the GitHub Actions workflow. This branch retains the repository's existing Ubuntu 24.04 runner. The bundled source specifies Ubuntu 26.04 for the newer QEMU dual-UART configuration. Use the bundled source for reproduction.

**Qualification pending** — The ARM guest completed its 30-minute trial. The x86-64 guest timed out while awaiting a resume response near minute 29. The repeat was paused. The original timeout remains unexplained.

See [the qualification boundary](../../docs/assurance/ISOLATION-38G.md) for the roles, emulator assumptions and limitations. The diagnostic images deliberately exercise failures. The package is an engineering candidate. Size, timing and test results do not establish a hardware speed record or whole-kernel verification.
