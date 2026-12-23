#!/usr/bin/env nu
# Builds the mdBook (docs/) into <trunk staging dir>/docs and rustdoc
# (including private items) into <trunk staging dir>/docs/api.
# Run by Trunk as a post_build hook; see Trunk.toml.

def main [] {
  cd ($env.TRUNK_SOURCE_DIR? | default ".")

  let target = "wasm32-unknown-unknown"
  let out = ($env.TRUNK_STAGING_DIR? | default "dist") | path join "docs"
  let api_out = $out | path join "api"

  rm -rf $out
  mkdir $out

  # 1. Build the mdBook from docs/ into <staging>/docs.
  ^mdbook build docs --dest-dir $out

  # 2. Build rustdoc into <staging>/docs/api, from a folder of its own. Cargo's
  # target folder can be shared between projects, and rustdoc merges its search
  # index with that of every crate ever documented there, which takes a minute.
  # The build folder stays the shared one, so nothing is compiled twice.
  let target_dir = (^cargo metadata --format-version 1 --no-deps | from json).target_directory
  let docs_dir = $target_dir | path join "moksha-docs"
  with-env { CARGO_TARGET_DIR: $docs_dir, CARGO_BUILD_BUILD_DIR: $target_dir } {
    ^cargo doc --document-private-items --no-deps --target $target
  }
  let doc_dir = $docs_dir | path join $target "doc"

  mkdir $api_out
  ls $doc_dir | each {|entry| cp -r $entry.name $api_out }

  # rustdoc has no root index for a single crate; redirect docs/api/ to it.
  [
    '<!DOCTYPE html>'
    '<meta charset="utf-8">'
    '<meta http-equiv="refresh" content="0; url=wgpu_test/index.html">'
    '<a href="wgpu_test/index.html">API Documentation</a>'
  ] | str join "\n" | save -f ($api_out | path join "index.html")
}
