# Moksha

A space-time simulator. Vibe coded successor to <https://github.com/nrayamajhee/moksha>

- [Read the book](https://nishan.rayamajhee.com/wgpu-test/docs/)
- [Read the API Docs](https://nishan.rayamajhee.com/wgpu-test/docs/api/wgpu_test/index.html)

Source available. All rights reserved. &copy; Nishan Rayamajhee

## TODO

- Understand the sharpness, x height, falloff and subdivision params in terrain LOD
- Why is the collider mesh falling behind so much of the rendering? Its causing fast car/shuttle to
  sink under terrain
- investigate axial tilt, how does tilt affect cold hot spots due to rotation of earth
- understand rain and snow parameters

---

## Guide for Agents

### Where things are

- Skills are under .agents/skills
- Docs are under /docs built with mdBooks
- API docs are inline rust doc comments

### Convention to follow

- Avoid nested modules.
  Only create nested modules if the inner module is large and the nesting is warranted.
- Reexport important sub-module structs to top level module
- All DOM UI is built using fluid rust library by Nishan Rayamajhee
- All CSS is done with tailwindcss
- Don't write too many tests. Test should be prioritize quality over quantity. They should be
  comprehensive not granular. If possible to test multiple related things at once, prefer that
  over multiple minor test files/functions.

### How to update docs

- Write concise but also elaborate doc comments.
- Don't explain what the code does nor how certain rust idioms work
- Explain tricky logic and magic numbers
- mdBook docs inside /docs serve these purposes:
  - Act as user manual
  - Serve as a guide to explain complex implementations (such as LOD, terrain genration, etc.)
  - They aren't an extension of rust docs. They shouldn't explain code structure or what certain
    file/module do.
  - However, do sprinkle /docs with good links to API docs
  - Have mermaid diagrams for architectural and flow diagrams
  - Have high quality svg images to explain complex visualization such as terrain LOD generation
  - Include rendered screenshots

### How to agent

- Whenever I ask for code generation/modification, spawn an agent. All requests go to this agent
- The main session's purpose to to chat with me, answer my questions succinctly. Don't generate
  output that will fill up the screen and require me to scroll. Prefer tables and diagrms when appropriate.
- After I respond to a summary saying implement or go build it, always spawn a sub-agent.
- Make all sub agents report back with a nice summary. Summary should be succinct like the main
  conversation
- Never spawn swarm of sub agents on your own. If you find some task that is a good use case, always
  prompt me and confirm before doing so.

