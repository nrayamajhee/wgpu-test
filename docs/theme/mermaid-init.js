// Renders fenced ```mermaid blocks in mdBook without requiring an external preprocessor.
(function () {
  const codeBlocks = document.querySelectorAll("pre > code.language-mermaid");
  if (!codeBlocks.length) return;

  const sources = [];
  codeBlocks.forEach((code) => {
    const pre = code.parentElement;
    const container = document.createElement("div");
    container.className = "mermaid";
    const source = code.textContent || "";
    container.dataset.mermaidSource = source;
    container.textContent = source;
    pre.replaceWith(container);
    sources.push(container);
  });

  function isDarkTheme() {
    const cls = document.documentElement.classList;
    return cls.contains("coal") || cls.contains("navy") || cls.contains("ayu");
  }

  const script = document.createElement("script");
  script.type = "module";
  script.textContent = `
    import mermaid from "https://cdn.jsdelivr.net/npm/mermaid@11/dist/mermaid.esm.min.mjs";

    async function renderAll() {
      const dark =
        document.documentElement.classList.contains("coal") ||
        document.documentElement.classList.contains("navy") ||
        document.documentElement.classList.contains("ayu");
      mermaid.initialize({
        startOnLoad: false,
        theme: dark ? "dark" : "default",
        securityLevel: "loose",
        themeVariables: {
          fontSize: "16px",
        },
        flowchart: {
          useMaxWidth: true,
          htmlLabels: true,
          nodeSpacing: 36,
          rankSpacing: 40,
          padding: 14,
        },
      });
      const nodes = document.querySelectorAll(".mermaid");
      nodes.forEach((node) => {
        node.removeAttribute("data-processed");
        if (node.dataset.mermaidSource) {
          node.textContent = node.dataset.mermaidSource;
        }
      });
      await mermaid.run({ nodes });
    }

    await renderAll();

    // Re-render Mermaid diagrams when the user switches mdBook themes.
    const observer = new MutationObserver(() => {
      renderAll();
    });
    observer.observe(document.documentElement, {
      attributes: true,
      attributeFilter: ["class"],
    });
  `;
  document.head.appendChild(script);
})();
