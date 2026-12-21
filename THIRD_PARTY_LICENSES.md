# Third-party licenses

KHEMNORA itself is MIT licensed (see [`LICENSE`](LICENSE)). This file records
the licenses of components that ship inside KHEMNORA binaries or are required
at runtime.

## llama.cpp / ggml

Included through the `llama-cpp-2` and `llama-cpp-sys-2` crates and statically
linked into builds with the default `neural` feature.

```text
MIT License

Copyright (c) 2023-2026 The ggml authors

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```

## Embedding model weights

Model weights are **not** distributed with KHEMNORA. Users install them
separately, and the license of the chosen model applies:

- `nomic-embed-text-v1.5`: Apache-2.0.
- `multilingual-e5-small`: MIT.

Any other GGUF embedding model keeps its own license; check it before
redistributing a model file or a vault that contains one.
