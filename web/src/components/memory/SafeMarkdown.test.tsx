import { render, screen } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { SafeMarkdown } from "./SafeMarkdown";
import { SearchSnippet } from "./SearchSnippet";

describe("SafeMarkdown security rules", () => {
  it("never renders raw HTML tags (script, img, svg, iframe, video, style, raw anchor)", () => {
    const hostile = [
      "# Heading",
      "",
      `<script>window.__xss = 1;</script>`,
      `<img src="https://evil.example/pixel.png" onerror="alert(1)" />`,
      `<svg onload="alert(1)"><circle r="10" /></svg>`,
      `<iframe src="https://evil.example/frame"></iframe>`,
      `<video poster="https://evil.example/p.png" src="https://evil.example/v.mp4"></video>`,
      `<style>body { background: url(https://evil.example/bg.png); }</style>`,
      `<a href="javascript:alert(1)">Raw link</a>`,
    ].join("\n");

    const { container } = render(<SafeMarkdown content={hostile} />);

    expect(container.querySelector("script")).toBeNull();
    expect(container.querySelector("img")).toBeNull();
    expect(container.querySelector("svg")).toBeNull();
    expect(container.querySelector("iframe")).toBeNull();
    expect(container.querySelector("video")).toBeNull();
    expect(container.querySelector("style")).toBeNull();
    expect(container.querySelector("a")).toBeNull();
    expect(screen.getByRole("heading", { name: "Heading" })).toBeInTheDocument();
  });

  it("turns Markdown images (including reference images) into plain external links and never renders <img>", () => {
    const markdown = [
      "![Architecture diagram](https://cdn.example.com/arch.png)",
      "",
      "![Ref diagram][ref-img]",
      "",
      "![Data payload](data:image/svg+xml;base64,PHN2Zy8+)",
      "",
      "![Script image](javascript:alert(1))",
      "",
      "[ref-img]: https://cdn.example.com/ref.png",
    ].join("\n");

    const { container } = render(<SafeMarkdown content={markdown} />);

    expect(container.querySelector("img")).toBeNull();

    const safeImgLink = screen.getByRole("link", { name: "Architecture diagram" });
    expect(safeImgLink).toHaveAttribute("href", "https://cdn.example.com/arch.png");
    expect(safeImgLink).toHaveAttribute("target", "_blank");
    expect(safeImgLink).toHaveAttribute("rel", "noopener noreferrer");

    const refImgLink = screen.getByRole("link", { name: "Ref diagram" });
    expect(refImgLink).toHaveAttribute("href", "https://cdn.example.com/ref.png");
    expect(refImgLink).toHaveAttribute("target", "_blank");
    expect(refImgLink).toHaveAttribute("rel", "noopener noreferrer");

    // Disallowed image schemes become non-clickable plain text
    expect(screen.queryByRole("link", { name: "Data payload" })).toBeNull();
    expect(screen.getByText("Data payload")).toBeInTheDocument();
    expect(screen.queryByRole("link", { name: "Script image" })).toBeNull();
    expect(screen.getByText("Script image")).toBeInTheDocument();
  });

  it("renders an image nested inside a link without nesting <a> inside <a>", () => {
    const errorSpy = vi.spyOn(console, "error").mockImplementation(() => {});
    try {
      const markdown =
        "[![Build badge](https://cdn.example.com/badge.png)](https://example.com/builds)";

      const { container } = render(<SafeMarkdown content={markdown} />);

      expect(container.querySelector("img")).toBeNull();
      expect(container.querySelector("a a")).toBeNull();

      const links = container.querySelectorAll("a");
      expect(links).toHaveLength(1);
      expect(links[0]).toHaveAttribute("href", "https://example.com/builds");
      expect(links[0]).toHaveAttribute("target", "_blank");
      expect(links[0]).toHaveAttribute("rel", "noopener noreferrer");
      expect(links[0]).toHaveTextContent("Build badge");
      expect(errorSpy).not.toHaveBeenCalled();
    } finally {
      errorSpy.mockRestore();
    }
  });

  it("allows only http:, https: and mailto: links (with target=_blank rel=noopener noreferrer) and renders other schemes as plain text", () => {
    const markdown = [
      "- [Docs](https://example.com/docs)",
      "- [Local](http://example.com/page)",
      "- [Contact](mailto:team@example.com)",
      "- [Run JS](javascript:alert(1))",
      "- [Mixed JS](JaVaScRiPt:alert(1))",
      "- [VBScript](vbscript:msgbox(1))",
      "- [Data URI](data:text/html,<script>alert(1)</script>)",
      "- [File URI](file:///etc/passwd)",
      "- [Proto Relative](//evil.example/secret)",
      "- [Relative](/internal/secret)",
    ].join("\n");

    render(<SafeMarkdown content={markdown} />);

    for (const [name, href] of [
      ["Docs", "https://example.com/docs"],
      ["Local", "http://example.com/page"],
      ["Contact", "mailto:team@example.com"],
    ] as const) {
      const link = screen.getByRole("link", { name });
      expect(link).toHaveAttribute("href", href);
      expect(link).toHaveAttribute("target", "_blank");
      expect(link).toHaveAttribute("rel", "noopener noreferrer");
    }

    for (const blocked of [
      "Run JS",
      "Mixed JS",
      "VBScript",
      "Data URI",
      "File URI",
      "Proto Relative",
      "Relative",
    ]) {
      expect(screen.queryByRole("link", { name: blocked })).toBeNull();
      expect(screen.getByText(blocked)).toBeInTheDocument();
    }
  });

  it("renders GFM tables and code blocks safely", () => {
    const markdown = [
      "| Key | Value |",
      "| --- | --- |",
      "| DB | SQLite |",
      "",
      "```ts",
      "const x = 1;",
      "```",
    ].join("\n");

    render(<SafeMarkdown content={markdown} />);
    expect(screen.getByRole("table")).toBeInTheDocument();
    expect(screen.getByText("SQLite")).toBeInTheDocument();
    expect(screen.getByText("const x = 1;")).toBeInTheDocument();
  });
});

describe("SearchSnippet", () => {
  it("highlights matched parts with <mark> elements and never interprets HTML", () => {
    const { container } = render(
      <SearchSnippet
        parts={[
          { text: "Use ", matched: false },
          { text: "SQLite", matched: true },
          { text: " and <script>alert(1)</script> for ", matched: false },
          { text: "storage", matched: true },
        ]}
      />,
    );

    expect(container.querySelector("script")).toBeNull();
    const marks = Array.from(container.querySelectorAll("mark")).map(
      (el) => el.textContent,
    );
    expect(marks).toEqual(["SQLite", "storage"]);
    expect(container.textContent).toBe(
      "Use SQLite and <script>alert(1)</script> for storage",
    );
  });

  it("preserves Markdown and wiki brackets verbatim while highlighting matched pieces", () => {
    const { container } = render(
      <SearchSnippet
        parts={[
          { text: "See [", matched: false },
          { text: "snapshots", matched: true },
          { text: "](https://example.com) and [[", matched: false },
          { text: "snapshots", matched: true },
          { text: "]].", matched: false },
        ]}
      />,
    );

    const marks = Array.from(container.querySelectorAll("mark")).map(
      (el) => el.textContent,
    );
    expect(marks).toEqual(["snapshots", "snapshots"]);
    expect(container.textContent).toBe(
      "See [snapshots](https://example.com) and [[snapshots]].",
    );
  });
});
