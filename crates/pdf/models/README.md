# OCR models

`eng.traineddata.gz` and `chi_sim.traineddata.gz` are gzip-compressed copies of
Tesseract's `tessdata_fast` models, downloaded from
<https://github.com/tesseract-ocr/tessdata_fast> on 2026-12-13. The models are
Apache-2.0 licensed; see `LICENSE.tessdata`. The upstream uncompressed SHA256
hashes are `7d4322bd2a7749724879683fc3912cb542f19906c83bcc1a52132556427170b2`
(`eng`) and `a5fcb6f0db1e1d6d8522f39db4e848f05984669172e584e8d76b6b3141e1f730`
(`chi_sim`). `SHA256SUMS` records the hashes of the compressed files vendored here.

The fast models are used instead of the larger best models so OCR can run
locally inside the application without a native Tesseract installation.
