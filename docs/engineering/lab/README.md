# Evidence bundle

Run from this directory with Python 3.11+ and SQLite FTS5. No downloads needed for these two checks.

    python3 check.py
    python3 score.py

The catalog contract is a minimal executable fixture. The scores are recomputed from recorded rankings. It prints top-1 correct, queries having a correct item in four, and all relevant items retrieved at four. Each set has bare and expanded prompts in order. Similarity uses one, any in three, hits in three. Candidate numbering follows cases.json, zero-based. Source audio is not included. The orchestral selection includes looped variants. Scores use folder and sample labels as weak ground truth.

For the synthetic dot-product timing test install NumPy 2.5.5, then run python scan.py with at least 3 GiB available. Reference machine ran Python 3.13 on Debian 13 x86-64, i5-6500T, CPU only. Timings are machine dependent. Results in scan.txt are milliseconds per query, p50 and p95.

## Reproduce inference separately

Optional network and model downloads, several GiB. Review upstream licenses, checksums and binaries first. Use a fresh isolated Linux x86-64 environment. Python 3.13 with CPU torch 2.8.0+cpu from PyTorch CPU wheels, transformers 4.57.3, scipy 1.18.1, numpy 2.5.5, Pillow and curl, git, dpkg-deb. Save this evidence bundle before reruns as the commands regenerate the JSON. Use empty sound directories. The scripts expect these relative paths. The model download step uses a specific upstream source file and release checksums. Verify the CLAP weight hash before loading.

    git clone https://github.com/ARahim3/DigUp.git
    git -C DigUp checkout dc2651ad8299160bbe91e972f857e1a1599a8419
    mkdir -p sound home clap drums/sound
    python obtain.py
    python prepare.py
    echo '5c289311f4a030d768af7ffbfdecd01b008aa64824211899a4e59f4f9d154fd1  clap/pytorch_model.bin' | sha256sum -c -
    DIGUP_MODELS=$PWD HOME=$PWD/home deb/usr/lib/DigUp/helper/digup index "$PWD/sound" --index "$PWD/idx"
    python measure.py gemma clap report
    cd drums
    ln -s ../deb ../clap ../home ../*.gguf .
    python download.py
    DIGUP_MODELS=$PWD HOME=$PWD/home deb/usr/lib/DigUp/helper/digup index "$PWD/sound" --index "$PWD/idx"
    python ../measure.py gemma clap report
    python ../similarity.py
    cd ..
    python score.py

Exact DigUp package SHA256 81396e63fd92601dffe4b65c6b9a2e496bcfda2d188eb24220a2431b68e03bd8. Reproduction steps consolidated from the original run. Download availability can change. Preserve project roots and avoid passing any private library to these research scripts.
