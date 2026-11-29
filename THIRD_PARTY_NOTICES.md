# Third-party components

AirMouse's own code is dual-licensed under MIT or Apache-2.0 (see `LICENSE-MIT`
and `LICENSE-APACHE`). The following components are **downloaded at install
time** by `scripts/fetch-deps.py`; they are not part of this repository.

| Component | Source | License |
|---|---|---|
| Palm detection model (`palm_detection_mediapipe_2023feb.onnx`) | [OpenCV Model Zoo](https://huggingface.co/opencv/palm_detection_mediapipe), converted from Google MediaPipe | Apache-2.0 |
| Hand landmark model (`handpose_estimation_mediapipe_2023feb.onnx`) | [OpenCV Model Zoo](https://huggingface.co/opencv/handpose_estimation_mediapipe), converted from Google MediaPipe | Apache-2.0 |
| ONNX Runtime 1.32 (`libonnxruntime.so`) | [microsoft/onnxruntime](https://github.com/microsoft/onnxruntime), taken from the official PyPI wheel | MIT |

Rust crate dependencies and their licenses are listed in `Cargo.lock`; run
`cargo license` (from the `cargo-license` crate) for a summary.
