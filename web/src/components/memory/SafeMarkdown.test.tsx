import { render, screen } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import { SafeMarkdown } from "./SafeMarkdown";
import { SearchSnippet } from "./SearchSnippet";

describe("SafeMarkdown security rules", () => {
  it("never renders raw HTML tags (script, img, svg, iframe, raw anchor)", () => {
    const hostile = [
      "# Heading",
      "",
      `<script>window.__xss = 1;</script>`,
      `<img src="https://evil.example/pixel.png" onerror="alert(1)" />`,
      `<svg onload="alert(1)"><circle r="10" /></svg>`,
      `<iframe src="https://evil.example/frame"></iframe>`,
      `<a href="javascript:alert(1)">Raw link</a>`,
    ].join("\n");

    const { container } = render(<SafeMarkdown content={hostile} />);

    expect(container.querySelector("script")).toBeNull();
    expect(container.querySelector("img")).toBeNull();
    expect(container.querySelector("svg")).toBeNull();
    expect(container.querySelector("iframe")).toBeNull();
    expect(container.querySelector("a")).toBeNull();
    expect(screen.getByRole("heading", { name: "Heading" })).toBeInTheDocument();
  });

  it("turns Markdown images into plain external links and never renders <img>", () => {
    const markdown = [
      "![Architecture diagram](https://cdn.example.com/arch.png)",
      "",
      "![Data payload](data:image/svg+xml;base64,PHN2Zy8+)",
      "",
      "![Script image](javascript:alert(1))",
    ].join("\n");

    const { container } = render(<SafeMarkdown content={markdown} />);

    expect(container.querySelector("img")).toBeNull();

    const safeImgLink = screen.getByRole("link", { name: "Architecture diagram" });
    expect(safeImgLink).toHaveAttribute("href", "https://cdn.example.com/arch.png");
    expect(safeImgLink).toHaveAttribute("target", "_blank");
    expect(safeImgLink).toHaveAttribute("rel", "noopener noreferrer");

    // Disallowed image schemes become non-clickable plain text
    expect(screen.queryByRole("link", { name: "Data payload" })).toBeNull();
    expect(screen.getByText("Data payload")).toBeInTheDocument();
    expect(screen.queryByRole("link", { name: "Script image" })).toBeNull();
    expect(screen.getByText("Script image")).toBeInTheDocument();
  });

  it("allows only http:, https: and mailto: links (with target=_blank rel=noopener noreferrer) and renders other schemes as plain text", () => {
    const markdown = [
      "- [Docs](https://example.com/docs)",
      "- [Local](http://example.com/page)",
      "- [Contact](mailto:team@example.com)",
      "- [Run JS](javascript:alert(1))",
      "- [Data URI](data:text/html,<script>alert(1)</script>)",
      "- [File URI](file:///etc/passwd)",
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

    for (const blocked of ["Run JS", "Data URI", "File URI", "Relative"]) {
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
  it("highlights bracketed matches with <mark> elements and never interprets HTML", () => {
    const { container } = render(
      <SearchSnippet snippet="Use [SQLite] and <script>alert(1)</script> for [storage]" />,
    );

    expect(container.querySelector("script")).toBeNull();
    const marks = Array.from(container.querySelectorAll("mark")).map(
      (el) => el.textContent,
    );
    expect(marks).toEqual(["SQLite", "storage"]);
    expect(container.textContent).toContain("<script>alert(1)</script>");
  });

  it("preserves literal Markdown brackets when query terms are provided", () => {
    const { container } = render(
      <SearchSnippet
        snippet="nightly [snapshots]. ![Architecture diagram](https://example.com/a.png)"
        query="snapshots"
      />,
    );

    const marks = Array.from(container.querySelectorAll("mark")).map(
      (el) => el.textContent,
    );
    expect(marks).toEqual(["snapshots"]);
    expect(container.textContent).toContain("![Architecture diagram]");
  });
});
