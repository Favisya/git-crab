"use strict";

function renderWikiLine(body, line, root, markdown) {
  const heading = markdown && /^(#{1,6})\s+(.+)$/.exec(line);
  const file = markdown && /^(!?)\[([^\]]*)\]\((uploads\/[a-f0-9]{32}\/[^/()\s]+)\)$/.exec(line);
  if (heading) return node("h" + heading[1].length, heading[2], body);
  if (file) {
    const wrap = node("p","",body);
    const url = root + "/" + file[3].split("/").map(encodeURIComponent).join("/");
    if (file[1]) {
      const image = document.createElement("img");
      image.src = url;
      image.alt = file[2];
      wrap.appendChild(image);
    } else link(wrap,file[2],url);
    wrap.dataset.markdown = line;
    wrap.contentEditable = "false";
    return wrap;
  }
  return node("p",line,body);
}

function wikiEditor(form, api, root) {
  const rich = byId("wiki-rich");
  const editor = byId("wiki-editor");
  const mode = byId("wiki-mode");
  const source = form.elements.content;
  source.dataset.testid = "markdown-editor-form-field";
  const submit = form.querySelector('[type="submit"]');
  const en = document.documentElement.lang.toLowerCase().startsWith("en");
  let block;
  const serialize = () => {
    source.value = Array.from(editor.childNodes, el => {
      if (el.nodeType === Node.TEXT_NODE) return el.textContent;
      if (el.dataset.markdown) return el.dataset.markdown;
      const heading = /^H([1-6])$/.exec(el.tagName);
      return (heading ? "#".repeat(Number(heading[1])) + " " : "") + el.innerText.replace(/\n$/,"");
    }).join("\n");
  };
  editor.oninput = serialize;
  byId("wiki-styles").parentNode.ontoggle = event => {
    if (!event.target.open) return;
    let selected = document.getSelection()?.anchorNode;
    if (selected?.nodeType === Node.TEXT_NODE) selected = selected.parentNode;
    block = selected && editor.contains(selected) ? selected.closest("p,div,h1,h2,h3,h4,h5,h6") : null;
  };
  for (const [tag, label] of [["p", en ? "Paragraph" : "Абзац"], ...[1,2,3].map(n=>["h"+n,(en ? "Heading " : "Заголовок ")+n])]) {
    const button = node("button",label,node("li","",byId("wiki-styles")));
    button.type = "button";
    button.onclick = () => {
      let target = block && block !== editor && editor.contains(block) ? block : editor.firstChild;
      const replacement = document.createElement(tag);
      replacement.textContent = target?.textContent || "";
      if (target) target.replaceWith(replacement); else editor.appendChild(replacement);
      byId("wiki-styles").parentNode.open = false;
      editor.focus();
      const range=document.createRange();
      range.selectNodeContents(replacement);
      range.collapse(false);
      const selection=document.getSelection();
      selection.removeAllRanges();
      selection.addRange(range);
      serialize();
    };
  }
  mode.onclick = () => {
    const open = rich.hidden;
    if (open) {
      editor.replaceChildren();
      for (const line of source.value.split("\n")) renderWikiLine(editor,line,root,true);
    } else serialize();
    rich.hidden = !open;
    byId("wiki-source-label").hidden = open;
    mode.textContent = open ? repoText("Markdown editor", "Редактор Markdown") : repoText("Rich text editor", "Форматированный редактор");
    (open ? editor : source).focus();
  };
  byId("wiki-upload").onchange = event => run(async () => {
    const input = event.target;
    const file = input.files[0];
    if (!file) return;
    submit.disabled = true;
    input.disabled = true;
    try {
      const form = new FormData();
      form.append("file",file);
      const response = await requestApi(api + "/attachments",{method:"POST",body:form});
      if (!response.ok) throw new Error("HTTP " + response.status);
      const attachment = await response.json();
      renderWikiLine(editor,attachment.link.markdown,root,true);
      serialize();
    } finally {submit.disabled=false; input.disabled=false; input.value="";}
  });
  return () => {
    rich.hidden=true;
    byId("wiki-source-label").hidden=false;
    mode.textContent = repoText("Rich text editor", "Форматированный редактор");
  };
}

async function wikiView(project, projectApi) {
  const view = byId("wiki-view");
  view.hidden = false;
  byId("code-view").hidden = true;
  const api = projectApi + "/wikis";
  const pages = await json(api);
  const listing = params.get("view") === "wiki-pages";
  const requested = params.get("wiki");
  const current = pages.find(p => p.slug === requested || (requested && p.slug === requested.replaceAll(" ", "-"))) ||
    ((!requested || requested.toLowerCase() === "home") && (pages.find(p => p.slug.toLowerCase() === "home") || (!requested && pages[0])));
  const pageUrl = slug => projectPath + "/-/wikis/" + slug.split("/").map(encodeURIComponent).join("/");
  const list = byId("wiki-pages");
  const heading = byId("wiki-heading");
  const title = p => p.slug === "home" ? "Home" : p.title;
  const directories = new Map([["", list]]);
  for (const p of pages) {
    let parent = list;
    let prefix = "";
    if (!listing) {
      for (const part of p.slug.split("/").slice(0,-1)) {
        prefix += "/" + part;
        if (!directories.has(prefix)) {
          const directory = node("details","",node("li","",parent));
          directory.open = true;
          const label = node("summary",part.replaceAll("-"," "),directory);
          label.dataset.testid = "wiki-directory-content";
          directories.set(prefix,node("ul","",directory));
        }
        parent = directories.get(prefix);
      }
    }
    const row = node("li", "", parent);
    const item = link(row, title(p), pageUrl(p.slug));
    item.dataset.testid = "wiki-page-link";
    item.dataset.qaPageName = listing ? p.slug : title(p);
    if (p.slug.includes("/")) node("small", p.slug, row);
  }
  byId("wiki-all").href = projectPath + "/-/wikis/pages";
  const editable = effectiveLevel(project) >= 30 && !project.archived && !project.marked_for_deletion_on;
  let selected;
  if (listing) heading.textContent = repoText("Wiki pages", "Страницы вики");
  else if (current) {
    selected = await json(api + "/" + encodeURIComponent(current.slug));
    dashboard.recordView("wiki",project.id,selected.wiki_page_meta_id);
    heading.textContent = selected.front_matter.title || title(selected);
    document.title = heading.textContent + " · " + project.name + " · GitCrab";
    let content = selected.content;
    if (Object.keys(selected.front_matter).length && content.startsWith("---\n")) {
      const end = content.indexOf("\n---\n",4);
      if (end >= 0) content = content.slice(end + 5);
    }
    const body = byId("wiki-content");
    for (const line of content.split("\n")) {
      if (line) renderWikiLine(body,line,projectPath + "/-/wikis",selected.format === "markdown");
    }
  } else {
    heading.textContent = requested ? repoText("Page not found", "Страница не найдена") : repoText("Wiki", "Вики");
    byId("wiki-empty").hidden = false;
  }
  const form = byId("wiki-form");
  const resetEditor = wikiEditor(form,api,projectPath + "/-/wikis");
  const showForm = existing => {
    resetEditor();
    form.hidden = false;
    byId("wiki-content").hidden = true;
    form.elements.title.value = existing ? existing.title : "";
    form.elements.path.value = existing ? existing.slug : "";
    form.elements.content.value = existing ? existing.content : "";
    form.elements.title.focus();
    form.onsubmit = event => {
      event.preventDefault();
      const dialog = byId("wiki-commit-dialog");
      dialog.showModal();
      const details = byId("wiki-confirm-form");
      details.elements.message.value = "";
      details.onsubmit = e => {
        e.preventDefault();
        run(async () => {
          const path = form.elements.path.value.trim();
          const title = form.elements.title.value.trim();
          const moved = path && (!existing || path !== existing.slug);
          const input = {content: form.elements.content.value};
          if (moved) input.title = "/" + path.replace(/^\/+/,"");
          else if (!existing || title !== existing.title) input.title = title;
          if (details.elements.message.value.trim()) input.message = details.elements.message.value;
          const url = existing ? api + "/" + encodeURIComponent(existing.slug) : api;
          const response = await sendJson(url,input,existing ? "PUT" : "POST");
          const saved = await response.json();
          location.href = pageUrl(saved.slug);
        });
      };
    };
  };
  byId("wiki-first").onclick = event => { event.preventDefault(); showForm(null); };
  byId("wiki-first").hidden = !editable || requested !== null;
  byId("wiki-edit").hidden = !editable || !selected;
  byId("wiki-edit").onclick = () => showForm(selected);
  if (editable && params.has("new_wiki_page")) showForm(null);
  const {mountWikiActions} = await loadGitLabUI("wiki");
  const wikiRepo = address => address?.replace(/\.git$/, ".wiki.git") || "";
  mountWikiActions(byId("wiki-stock-actions"), {
    canCreateNewPage: editable,
    canDelete: editable && Boolean(selected) && effectiveLevel(project) >= 40,
    pagePersisted: Boolean(selected),
    wikiUrl: selected ? pageUrl(selected.slug) : "",
    pageHeading: heading.textContent,
    csrfToken: "",
    newUrl: projectPath + "/-/wikis?new_wiki_page=1",
    cloneHttpUrl: wikiRepo(project.http_url_to_repo),
    cloneSshUrl: wikiRepo(project.ssh_url_to_repo),
    remove: async () => {
      await sendJson(api + "/" + encodeURIComponent(selected.slug), undefined, "DELETE");
      location.assign(projectPath + "/-/wikis");
    },
    failure: notice,
  });
  byId("wiki-cancel-commit").onclick = () => byId("wiki-commit-dialog").close();
}
