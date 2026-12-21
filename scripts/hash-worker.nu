#!/usr/bin/env nu
# Gives the leaf worker's files hashed names, like the main app's.
# Run by Trunk as a post_build hook; see Trunk.toml.
#
# Trunk never hashes a worker's files, so a browser could pair an old cached
# `leaf-worker.js` with a new `leaf-worker_bg.wasm` and fail to link them.
# This renames both and the loader after a hash of their contents, and names
# the loader in index.html's `<meta name="leaf-worker">`, where the app looks
# for it (src/world/planet/jobs.rs).

def main [] {
  let staging = $env.TRUNK_STAGING_DIR? | default "dist"
  let js = $staging | path join "leaf-worker.js"
  let wasm = $staging | path join "leaf-worker_bg.wasm"
  let index = $staging | path join "index.html"
  # Where the site is served from, e.g. /wgpu-test/, so the page's own path doesn't matter.
  let base = $env.TRUNK_PUBLIC_URL? | default "/"

  let hash = [(open --raw $js | hash sha256) (open --raw $wasm | hash sha256)]
    | str join
    | hash sha256
    | str substring 0..15
  let name = $"leaf-worker-($hash)"

  mv $js ($staging | path join $"($name).js")
  mv $wasm ($staging | path join $"($name)_bg.wasm")
  rm -f ($staging | path join "leaf-worker_loader.js")
  # A wasm that fails to load rejects a promise, which the page never hears
  # of; thrown again it fires the worker's `error` event, and the app builds
  # that worker's patches elsewhere.
  $"importScripts\(\"./($name).js\"\);wasm_bindgen\(\"./($name)_bg.wasm\"\).catch\(e => setTimeout\(\(\) => { throw e; }\)\);"
    | save -f ($staging | path join $"($name)_loader.js")

  open --raw $index
    | str replace "</head>" $"<meta name=\"leaf-worker\" content=\"($base)($name)_loader.js\" />\n</head>"
    | save -f $index
}
