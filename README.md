# Moksha

A space-time simulator. Vibe coded successor to <https://github.com/nrayamajhee/moksha>

Source available. All rights reserved. &copy; Nishan Rayamajhee

## Guide for Agents

### Where things are

- Skills are under .agents/skills
- Docs are under /docs built with mdBooks
- API docs are inline rust doc comments

### Convention to follow

- Avoid nested modules.
  Only create nested modules if the inner module is large and the nesting is warranted.
- Reexport important sub-module structs to top level module
- All DOM UI is built using fluid by Nishan Rayamajhee
- All CSS is done with tailwindcss
- Don't write too many tests. Test should be prioritize quality over quantity. They should be
  comprehensive not granular. If possible to test multiple related things at once, prefer that
  over multiple minor tests.

### How to update docs

- Write concise but also elaborate doc comments.
- Don't explain what the code does or how certain rust idioms work
- Explain tricky logic and magic numbers
- mdBook docs inside /docs serve these purposes:
  - Act as user manual
  - Serve as a guide to explain the complex implementation (such as LOD, terrain genration, etc.)
  - They aren't an extension of rust docs. They shouldn't explain code structure or what certain
    file/module
  - Have mermaid diagrams for architectural and flow diagrams
  - Have high quality svg images to explain complex visualization such as terrain LOD generation

## TODO

- Rift noise needs tweaking. there are no deep trenches
