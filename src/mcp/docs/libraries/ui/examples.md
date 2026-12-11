# UI — Examples

**Status:** Old toolchain (compiler 0.33.198, plugin frame.ui 3.3.7, clean-server 1.9.129)
**Mirrors:** new specs components/framework/libraries/ui/examples.md (working specs copied 2026-12-04)
**Audience:** application developers learning `frame.ui` from worked examples.
**Scope:** complete examples of a static page, a data-driven page with a companion, and an interactive component.

## 15. Examples

**Each example shows one complete pattern; it was compiled with the old toolchain and, where it renders on the server, requested with `curl`.**

### 15.1 Simple Page

**What this shows:** a page with no data. See [Pages §3.1](pages.md#31-basic-page).

### 15.2 Dynamic Page with Data

**What this shows:** a blog detail page loading its data through a companion file.

```clean
// main.cln
package: Blog
	version: "1.0.0"

	target: server
		plugins: [frame.ui, frame.server]
		entry: app/server/main.cln
```

```clean
// app/ui/web/pages/blog/[slug].cln
functions:
	any load(Request request)
		string slug = request.params.slug.asString() onError ""
		list<string> comments = ["a<b", "c"]
		return { post: { title: slug, body: "<em>hi</em>" }, comments: comments, count: comments.length() }
```

```html
<!-- app/ui/web/pages/blog/[slug].html -->
<page layout="main"></page>
<article class="blog-post">
    <h1>{post.title}</h1>
    <div class="content">{!post.body}</div>
    <ul><li cl-iterate="c in comments">{c}</li></ul>
    <p cl-if="count == 0">No comments</p>
    <p cl-else>{count} comments</p>
    <comment-form post-id="{post.title}"></comment-form>
</article>
```

```clean
// app/ui/web/components/CommentForm.cln
component CommentForm:
	inputs:
		string postId

	html:
		<form class="comment-form" method="post" action="/api/comments">
			<input type="hidden" name="postId" value="{postId}">
			<textarea name="content" placeholder="Write a comment..."></textarea>
			<button type="submit">Post Comment</button>
		</form>
```

Notes for the old toolchain:

- Data logic would live in `app/logic/` with frame.data (see [Data Binding §5.2](data-binding.md#52-page-data-companion-file-pattern)); this example returns literal data so it runs without a database.
- Page templates take names and field paths only: `{comments.length}` or `{formatDate(...)}` are build errors (`FRAME-UI-E039`), so `load()` returns `count` ([Data Binding §5.1](data-binding.md#51-interpolation-syntax)). Every name the page reads (`post`, `comments`, `count`, the `cl-iterate` variable `c`) is a key `load()` returns, so the page passes the build-time name check.
- `component CommentForm:` gives the tag `<comment-form>`.

`/blog/hi` renders the article with `<h1>hi</h1>`, the two escaped comments, `<p>2 comments</p>` and the form (tested with clean-server).

> **Decided:** the new example's `{comments.length}` and `{formatDate(post.createdAt)}` are not written; a placeholder holds a name or field path only and `load()` prepares the values (decision UI-32).

### 15.3 Interactive Component

**What this shows:** a hydrated component with local state, two-way binding and a click handler.

```clean
// app/ui/web/components/CommentDraft.cln
component CommentDraft:
	client = "on"

	inputs:
		string postId = ""

	state:
		string draft = ""
		boolean submitting = false

	functions:
		void submitComment()
			submitting = true
			string body = ui.formJson(".comment-form")
			ui.updateElement("#comment-status", body)
			draft = ""
			submitting = false

	html:
		<form class="comment-form" onsubmit.prevent="submitComment">
			<textarea cl-bind="draft" placeholder="Write a comment..."></textarea>
			<button type="submit" cl-if="submitting == false">Post Comment</button>
			<button type="button" disabled cl-if="submitting">Posting...</button>
			<p id="comment-status"></p>
		</form>
```

The handler runs in the browser module, so it does not write to the database itself (the new example's `Comment.insert:` in the handler is a database call in the browser; feedback item on the new spec): it hands the form to an HTTP call (frame.client or a page `POST`).
