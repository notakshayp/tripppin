## Runtime and shipped assets

| Component | Version / pin | License or status | Source and notes |
|---|---|---|---|
| llama.cpp | 1.0.0; source archive SHA-512 pinned in `alpine/packages/llama-cpp-vulkan/APKBUILD` | MIT (APKBUILD) | Separate Alpine process/package; https://github.com/ggml-org/llama.cpp |
| whisper.cpp | 1.9.6; source archive SHA-512 pinned in `alpine/packages/whisper-cpp/APKBUILD` | MIT (APKBUILD) | Separate Alpine process/package; https://github.com/ggml-org/whisper.cpp |
| Whisper speech model files | Hugging Face revision `5359861c739e955e79d9a303bcbc70fb988958b1`; four named files and SHA-256 values in `crates/trip/src/voice.rs` | Original [Whisper weights](https://github.com/openai/whisper) under MIT. Review the quantizer and translated model card before redistribution. | https://huggingface.co/ggerganov/whisper.cpp/tree/5359861c739e955e79d9a303bcbc70fb988958b1; downloaded separately at runtime |
| Inter and JetBrains Mono bundled fonts | Files in `crates/desktop/fonts/` and copies in `crates/widgets/assets/` | SIL Open Font License 1.1; license texts alongside desktop font files (`OFL-Inter.txt`, `OFL-JetBrainsMono.txt`) | Bundled font binaries; widget copies should retain corresponding notices in distributions |
| Alpine system fonts | `font-jetbrains-mono`, `font-inter`, Adwaita, Font Awesome, Noto variants, DejaVu, Droid listed in `alpine/packages/tripppin-base/APKBUILD` | Per-package license identifiers not pinned here; consult Alpine v3.24.4 package metadata and upstream notices | Installed from Alpine repositories; transitive package versions vary with repository snapshot |
| espeak-ng | Alpine package dependency in `alpine/packages/tripppin-base/APKBUILD` | GPL-3.0-or-later (Alpine 3.24 package metadata) | External executable/library dependency, separate process/package |
| pipewire-echo-cancel | Alpine package dependency in `alpine/packages/tripppin-base/APKBUILD` | MIT | External runtime package/tool; distributed under its own license |
| pcaudiolib | Runtime dependency of espeak-ng | GPL-3.0-or-later | Kept as an external package/process; not linked into the Apache-2.0 Rust binaries |
| Other Alpine runtime packages | Direct dependencies listed in `alpine/packages/tripppin-base/APKBUILD`, `alpine/packages/llama-cpp-vulkan/APKBUILD`, and `alpine/packages/whisper-cpp/APKBUILD` | No complete resolved package/license inventory checked in; license/version unknown here | Image builder pins Alpine 3.24.4 base/aports in `alpine/build/Containerfile`; runtime package resolution still needs an APK repository snapshot to enumerate completely |

## Scope and known gaps

Cargo metadata enumerates the resolved Cargo.lock graph, including target-specific packages, and reports declared license metadata; it does not verify SPDX expressions against source files. The two vendored path crates are shown as workspace/path dependencies; consult `vendor/*/Cargo.toml` and their upstream license files. This is not a legal determination.

The build also uses Alpine packages and build tools, whose complete transitive package set is determined by the repository snapshot at image-build time. For the installed runtime package versions and SPDX license identifiers on a live Alpine system, run:

```sh
awk -F':' '/^P:/{p=$2} /^V:/{v=$2} /^L:/{l=$2} /^$/{if(p) printf "%s\t%s\t%s\n",p,v,l; p=v=l=""}' /lib/apk/db/installed | sort
```

Archive that output with a release. This reports installed package metadata (including blank license fields) and is not a full source SBOM. Model licenses above are repository declarations, not independent verification of model weights or quantized conversions.
