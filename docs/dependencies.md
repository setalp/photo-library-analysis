# Dependencies

| Dependency | Purpose and pins |
| --- | --- |
| MLX, MLX Swift LM, Hugging Face Transformers for Swift | Local inference; [Package.resolved](../worker/Package.resolved). |
| OpenCV, YuNet, SFace | Face detection and recognition; [Package.swift](../worker/Package.swift) and [faces.py](../scripts/build/faces.py). |
| Gemma | Separately downloaded model; [manifest](../contracts/development-model.json). |
| Tesseract, Leptonica, tessdata | English/Hindi OCR; [ocr.py](../scripts/build/ocr.py). |
| GeoNames, Natural Earth | Offline locality lookup and map; [attribution](../data/README.md). |
| OpenStreetMap regional data, Noto Sans | Prepared detailed local maps and English labels; [pack contract](../contracts/map-pack-v1.md). |
| Rust crates | Engine dependencies; [Cargo.toml](../Cargo.toml) and [Cargo.lock](../Cargo.lock). |
| Google Gemini (optional) | The AI dossier and quiz, with your own key; [prompts](../contracts/README.md). |

Dependencies retain their upstream terms. Build scripts collect dependency
notices into app bundles. This repository does not declare a project-wide license.
