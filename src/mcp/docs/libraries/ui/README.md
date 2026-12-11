# UI

**Status:** Old toolchain (compiler 0.33.198, plugin frame.ui 3.3.7, clean-server 1.9.129)
**Mirrors:** new specs components/framework/libraries/ui/README.md (working specs copied 2026-12-04)
**Audience:** Application developers building browser interfaces.
**Scope:** The `frame.ui` plugin and the index of its pages.
**Gap report:** [`foundation/convergence/gaps/lib-ui.md`](../../../convergence/gaps/lib-ui.md)

> **Section numbers.** The pages of this folder share one section numbering, kept from the former single specification so links stay valid. Each page continues it, so a page may start at, say, §23.

## Pages of this folder

| Page | Sections | What it covers |
|------|----------|----------------|
| [UI](README.md) (this page) | §1 | Introduction: what the plugin is and where UI source lives |
| [Architecture](architecture.md) | §2, §7, §13, §14, §18, §31 | Architecture overview, hydration, file structure, build output, incremental DOM patching, plugin lifecycle |
| [Pages and Layouts](pages.md) | §3, §8 | Page structure in HTML, layouts |
| [Components](components.md) | §4, §19, §30 | Custom tags (components), live streaming elements (`cl-stream`), error boundaries |
| [Data Binding](data-binding.md) | §5 | Data binding |
| [Events](events.md) | §6, §20, §21 | Event handling, the context menu event, global keyboard shortcuts |
| [Forms](forms.md) | §9 | Forms |
| [Styling](styling.md) | §10, §22 | Styling, CSS variable runtime manipulation |
| [Accessibility](accessibility.md) | §11, §23 | Accessibility, focus management |
| [Security](security.md) | §12 | Security |
| [Examples](examples.md) | §15 | Examples |
| [Browser APIs](browser-apis.md) | §16, §17, §24–§29 | DOM queries, iframe bridge, browser storage, file download, clipboard, observers, toasts, client-side navigation |
| [Host Interfaces](host-functions.md) | §32 | Bridge function reference |

---

## 1. Introduction

**`frame.ui` builds web pages from plain HTML plus custom tags defined as Clean components.**

**frame.ui** is an **HTML-first**, component-based UI plugin for the Clean Framework. Pages are written in **standard HTML** with custom tags defined by Clean Language components. This gives:

- **Designer-friendly** pages: edit them in any HTML editor
- **Standard tooling**: Emmet, Prettier and HTML validators work on the pages
- **Little to learn**: web developers already know HTML
- **SEO-ready** output: pages are rendered on the server by default

`frame.ui` is a plugin. An app turns it on in its manifest. Today the old compiler finds pages and components only through a `package:` manifest with a target:

```clean
package: MyApp
	version: "1.0.0"

	target: server
		plugins: [frame.ui, frame.server]
		entry: app/server/main.cln
```

A single-file program can also write `libraries: ui` as its first section; then only the blocks in that file are processed (no page folder scan).

> **Not ported (class D):** the library as a package resolved through `clean.toml` and put in scope per folder with `clean.toml [folders]`; the old plugin owns its folders through `plugin.toml [paths] owns`. Apps write `libraries: ui, server` as in the new spec (gaps UI-01, UI-02).

UI source lives under `app/ui/web/pages/`, `app/ui/web/components/` and `app/ui/web/layouts/`. The compiler hands `component` and `html` blocks to `frame.ui` (its `plugin.toml [handles] blocks`; a `page`, `styles` or `tags` block is still handed to it only to be reported as removed), and hands the `.html` pages to the plugin's `process_html` and `assemble` exports. Page state companions live in `app/state/` ([Data Binding §5.2](data-binding.md#state-companion)).
