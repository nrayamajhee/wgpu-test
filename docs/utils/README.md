# Utils (`src/utils/`)

Small shared helpers used across WebGPU / JS interop code.

## Functions

- **`iter_to_array<T>(iterable: impl IntoIterator<Item = T>) -> js_sys::Array`**
  (`src/utils/mod.rs`): converts any Rust iterator of `Into<JsValue>` items into
  a `js_sys::Array`, required by many `web_sys` WebGPU descriptor builders
  (vertex buffer layouts, bind group entries, color targets, etc.).
