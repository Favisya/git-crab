"use strict";

function repoText(english, russian) {
  return document.documentElement.lang.startsWith("ru") ? russian : english;
}

function repoIcon(id) {
  const svg = document.createElementNS("http://www.w3.org/2000/svg", "svg");
  svg.setAttribute("class", "repo-icon");
  svg.setAttribute("aria-hidden", "true");
  const shape = document.createElementNS(svg.namespaceURI, "use");
  shape.setAttribute("href", id.startsWith("file:") ? "/assets/repository/file-icons.svg#" + id.slice(5) : "/assets/icons-c33971e20f30a791de3ca935bad7098d65eac64b537ff98fed28c2589f917fd9.svg#" + id);
  svg.append(shape);
  return svg;
}

function repoSize(bytes) {
  for (const [unit, factor] of [["GiB", 1073741824], ["MiB", 1048576], ["KiB", 1024]]) {
    if (bytes >= factor) return Number((bytes / factor).toFixed(2)) + " " + unit;
  }
  return bytes + " B";
}

function repoAgo(value) {
  const seconds = Math.max(0, (Date.now() - new Date(value).getTime()) / 1000);
  for (const [unit, size] of [["year",31536000],["month",2592000],["week",604800],["day",86400],["hour",3600],["minute",60],["second",1]]) {
    const count = Math.floor(seconds / size);
    if (count || unit === "second") return new Intl.RelativeTimeFormat(document.documentElement.lang).format(-count, unit);
  }
}

function repoTime(parent, value) {
  const element = node("time", repoAgo(value), parent);
  element.dateTime = value;
  element.title = new Date(value).toLocaleString();
}

function commitLink(parent, commit) {
  return link(parent, commit.title || commit.id.slice(0,8), projectPath + "/-/commit/" + commit.id);
}

function repoPath(path, leaf) {
  return path ? path + "/" + leaf : leaf;
}

function repoShortRef(ref) {
  return ref.replace(/^refs\/(heads|tags)\//, "");
}

function repoRefMenu(ui, info, available) {
  const element = byId("repository-ref");
  if (!available) {
    element.hidden = true;
    return;
  }
  ui.mountRefSelector(element, {
    projectId: String(info.id),
    selected: currentRef,
    defaultBranch: info.default_branch,
    changed: ref => location.assign(viewUrl("", false, ref)),
  });
}

function repoCrumbs() {
  const trail = byId("trail");
  const segments = currentPath.split("/").filter(Boolean);
  link(trail, decodeURIComponent(projectName), viewUrl(""));
  segments.forEach((name, index) => {
    node("span", "/", trail);
    if (index === segments.length - 1) node("strong", name, trail);
    else link(trail, name, viewUrl(segments.slice(0, index + 1).join("/")));
  });
}

function repoMarkdown(container, source, path) {
  return renderProjectMarkdown(container, source, new URL(viewUrl(path, true), location.origin));
}

async function renderProjectMarkdown(container, source, baseURL) {
  const [{marked}, {default:sanitize}] = await Promise.all([
    import("/assets/repository/marked.js"), import("/assets/repository/purify.js"),
  ]);
  let html;
  if (projectWikiLinks?.tracker) {
    const project = encodeURIComponent(parts.map(decodeURIComponent).join("/"));
    const response = await requestApi("/api/project-navigation/markdown/"+project, {
      method:"POST", headers:{"Content-Type":"application/json"}, body:JSON.stringify({text:source}),
    });
    if (response.ok) html = (await response.json()).html;
  }
  const fragment = sanitize.sanitize(html ?? marked.parse(source, {gfm:true}), {
    RETURN_DOM_FRAGMENT:true,
    ALLOWED_TAGS:["p","br","h1","h2","h3","h4","h5","h6","ul","ol","li","pre","code","strong","em","del","blockquote","table","thead","tbody","tr","th","td","hr","a","img","input"],
    ALLOWED_ATTR:["href","src","alt","title","type","checked","disabled","start","align"],
    ALLOW_DATA_ATTR:false,
  });
  for (const input of fragment.querySelectorAll("input")) {
    if (input.type === "checkbox") input.disabled = true;
    else input.remove();
  }
  for (const [tag, attribute] of [["a","href"],["img","src"]]) {
    for (const element of fragment.querySelectorAll(tag+"["+attribute+"]")) {
      const value = element.getAttribute(attribute);
      if (value.startsWith("#")) continue;
      try {
        const target = new URL(value, baseURL);
        if (!(["http:", "https:"].includes(target.protocol) || (tag === "a" && target.protocol === "mailto:"))) {
          element.removeAttribute(attribute);
        } else if (tag === "img" && target.origin === location.origin && !/^([a-z]+:|\/)/i.test(value)) {
          target.pathname = target.pathname.replace("/-/blob/", "/-/raw/");
          element.src = target;
        } else element.setAttribute(attribute, target.href);
      } catch {
        element.removeAttribute(attribute);
      }
    }
  }
  container.replaceChildren(fragment);
}

async function highlightSource(destination, text, name) {
  const extensions = {
    rs:"rust", js:"javascript", jsx:"javascript", ts:"typescript", tsx:"typescript",
    py:"python", rb:"ruby", go:"go", sh:"bash", bash:"bash", json:"json", css:"css",
    md:"markdown", html:"xml", svg:"xml", xml:"xml", cpp:"cpp", hpp:"cpp", h:"c", c:"c",
    yaml:"yaml", yml:"yaml", toml:"ini", ini:"ini", sql:"sql", diff:"diff", patch:"diff",
  };
  const language = extensions[name.split(".").at(-1).toLowerCase()];
  if (!language) return;
  const {default:highlight} = await import("/assets/repository/highlight.js");
  destination.innerHTML = highlight.highlight(text, {language, ignoreIllegals:true}).value;
}

function repoClone(ui, info, hasCommit, isDirectory) {
  const compare = byId("compare-code");
  compare.href = projectPath + "?view=compare";
  compare.textContent = repoText("Compare revisions", "Сравнить версии");
  if (!isDirectory) return;
  ui.mountCodeMenu(byId("repo-clone"), {
    httpUrl: info.http_url_to_repo,
    sshUrl: info.ssh_url_to_repo || "",
    directoryDownloadLinks: hasCommit ? gitLabArchiveLinks("/api/v4/projects/" + info.id, currentRef) : [],
    currentPath,
    showWebIdeButton: false,
  });
}

async function repoLastCommit() {
  const latest = await json(apiUrl("commits", currentPath) + "&limit=1");
  const commit = latest[0];
  if (!commit) return;
  const card = byId("last-commit-card");
  card.hidden = false;
  const avatar = node("span", (commit.author || "?")[0].toUpperCase(), card);
  avatar.className = "repo-commit-avatar";
  const content = node("div", "", card);
  content.className = "repo-commit-info";
  commitLink(content, commit).dataset.testid = "commit-content";
  const by = node("div", "", content);
  by.dataset.testid = "committer";
  by.append(commit.author + repoText(" authored ", " · "));
  repoTime(by, commit.date);
  const id = node("button", commit.id.slice(0,8), card);
  id.dataset.testid = "last-commit-id-label";
  id.className = "repo-sha";
  id.append(repoIcon("copy-to-clipboard"));
  id.title = "Copy commit SHA";
  id.onclick = () => run(() => navigator.clipboard.writeText(commit.id));
  const historyLink = link(card, repoText("History","История"), viewUrl(currentPath).replace("/-/tree/", "/-/commits/"));
  historyLink.dataset.testid = "last-commit-history";

}

async function repoInfo(info, refs, tree) {
  const side = byId("repository-information");
  side.hidden = false;
  const about = node("section", "", side);
  node("h2", repoText("Project information","Информация о проекте"), about);
  const projectID = node("span", "Project ID: " + info.id, about);
  projectID.className = "repo-sr";
  projectID.dataset.testid = "project-id-content";
  if (info.description) node("p", info.description, about);
  const stats = node("ul", "", side);
  function stat(icon, text, callback) {
    const item = node("li", "", stats);
    item.append(repoIcon(icon));
    if (callback) {
      const button = node("button", text, item);
      button.onclick = callback;
    } else item.append(text);
  }
  const count = (n, item) => n + " " + item + (n === 1 ? "" : "s");
  const commits = await requestApi(projectApi + "/repository/commits?per_page=1");
  if (commits.ok && commits.headers.has("x-total")) stat("commit", count(Number(commits.headers.get("x-total")), "Commit"), () => {
    byId("repository-history").open = true;
    byId("repository-history").scrollIntoView();
  });
  const branches = refs.filter(v => v.startsWith("refs/heads/")).length;
  stat("branch", branches + (branches === 1 ? " Branch" : " Branches"), () => { location.href = projectPath + "/-/branches"; });
  stat("tag", count(refs.length - branches, "Tag"), () => { location.href = projectPath + "/-/tags"; });
  if (info.statistics) stat("disk", repoSize(info.statistics.storage_size) + " Project Storage");
  const features = node("ul", "", side);
  if (byId("readme-preview").dataset.path) {
    const li = node("li", "", features);
    li.append(repoIcon("document"));
    link(li, "README", "#readme-preview");
  }
  const wiki = projectWikiLinks;
  if (wiki?.confluence || (wiki?.builtin ?? info.wiki_enabled)) {
    const li = node("li", "", features);
    li.append(repoIcon("book"));
    if (wiki?.confluence) link(li, "Confluence", projectPath + "/-/wikis/-/confluence");
    else link(li, "Wiki", projectPath + "/-/wikis");
  }
  if (wiki?.external) {
    const li = node("li", "", features);
    li.append(repoIcon("book"));
    const external = link(li, "External wiki", wiki.external);
    external.target = "_blank";
    external.rel = "noopener noreferrer";
  }
  repoQuickStarts(info, tree, features);
  if (effectiveLevel(info) >= 30) {
    const li = node("li", "", features);
    li.append(repoIcon("plus"));
    link(li, "Set up CI/CD", projectPath + "?view=pipelines");
  }
  if (info.created_at) {
    const footer = node("section", "", side);
    node("h2", repoText("Created on","Дата создания"), footer);
    node("p", new Date(info.created_at).toLocaleDateString(document.documentElement.lang, {dateStyle:"long"}), footer);
  }
}

let repositoryFileIcon;
function repoEntryIcon(entry) {
  if (entry.kind === "tree") return "folder";
  if (entry.mode === "120000") return "symlink";
  return "file:" + (repositoryFileIcon(entry.name) || "file");
}

async function repoRows(ui, tree, info) {
  const wrapper = byId("tree-table-wrap");
  if (tree.entries.length) {
    ui.mountRepositoryTable(wrapper, {
      tree, ref: repoShortRef(currentRef), path: currentPath, repoPath: projectPath, viewUrl,
      loadCommit: path => json(endpoint + "/commits?" + new URLSearchParams({ref:tree.commit,path,limit:1})),
      onError: error => notice(error.message),
    });
  } else {
    node("p", repoText("The repository for this project is empty", "В репозитории пока нет коммитов."), wrapper);
  }
  const entry = tree.entries.find(item => item.browseable && item.kind === "blob" && /^readme(?:\.md|\.markdown|\.txt)?$/i.test(item.name));
  const readme = entry && {entry, path:repoPath(currentPath, entry.name)};
  if (readme) {
    const blob = await json(endpoint + "/file?" + new URLSearchParams({ref:tree.commit, path:readme.path}));
    if (blob.text !== null) {
      byId("readme-preview").hidden = false;
      byId("readme-preview").dataset.path = readme.path;
      const header = byId("readme-title");
      node("strong", readme.entry.name, header).prepend(repoIcon("markdown-mark-solid"));
      if (effectiveLevel(info) >= 30 && currentRef.startsWith("refs/heads/") && !info.archived && !info.marked_for_deletion_on) {
        link(header, "Edit file", repoOperationUrl("edit", readme.path)).dataset.testid = "edit-readme-button";
      }
      const target = byId("readme-content");
      if (/\.m(arkdown|d)$/i.test(readme.path)) await repoMarkdown(target, blob.text, readme.path);
      else node("pre", blob.text, target);
    }
  }
}

async function repoBlob(blob) {
  byId("tree-table-wrap").hidden = true;
  byId("preview").hidden = false;
  const name = currentPath.split("/").at(-1);
  byId("blob-name").textContent = name;
  byId("blob-name").prepend(repoIcon(repoEntryIcon({name})));
  byId("file-size").textContent = repoSize(blob.size);
  const fileApi = projectApi + "/repository/files/" + encodeURIComponent(currentPath);
  const raw = fileApi + "/raw?" + new URLSearchParams({ref:blob.commit,lfs:"true"});
  const download = byId("download-file");
  download.href = raw; download.download = name;
  download.replaceChildren(repoIcon("download")); download.title = "Download"; download.setAttribute("aria-label", "Download");
  const source = byId("source"), numbers = byId("line-numbers");
  source.textContent = blob.text ?? repoText("File preview is unavailable. Download the file to view it.", "Предпросмотр недоступен. Скачайте файл для просмотра.");
  const copy = byId("copy-file");
  copy.replaceChildren(repoIcon("copy-to-clipboard")); copy.title = "Copy file contents";
  copy.hidden = blob.text === null;
  copy.onclick = () => run(() => navigator.clipboard.writeText(blob.text));
  if (blob.text !== null) {
    await highlightSource(source, blob.text, name);
    blob.text.split("\n").forEach((_, index) => {
      const anchor = link(numbers, String(index+1), "#L" + (index+1));
      anchor.id = "L"+(index+1);
    });
    byId("show-blame").textContent = repoText("Blame", "Авторы строк");
    if (blob.text) lineAuthors(fileApi, blob.commit, blob.text);
    const hashLine = /^#L\d+$/.test(location.hash) ? byId(location.hash.slice(1)) : null;
    if (hashLine) requestAnimationFrame(() => hashLine.scrollIntoView({block:"center"}));
    if (/\.m(arkdown|d)$/i.test(name)) {
      const rich = byId("rich-source"), plain = byId("blob-code"), preview = byId("blob-rich");
      await repoMarkdown(rich, blob.text, currentPath);
      plain.hidden = preview.hidden = false;
      function mode(showRich) {
        rich.hidden = !showRich;
        source.parentElement.hidden = showRich;
        plain.setAttribute("aria-pressed", String(!showRich));
        preview.setAttribute("aria-pressed", String(showRich));
      }
      plain.onclick = () => mode(false); preview.onclick = () => mode(true);
      byId("show-blame").addEventListener("click", () => mode(false));
      mode(!hashLine);
    }
    if (blob.text && params.get("blame") === "1") byId("show-blame").click();
  }
}

async function repoSidebar() {
  const menu = byId("file-navigation"), search = byId("file-search");
  byId("file-browser").hidden = false;
  async function directory(container, path) {
    const tree = await json(apiUrl("tree", path));
    for (const entry of tree.entries) {
      if (!entry.browseable) continue;
      const itemPath = repoPath(path, entry.name);
      const li = node("li", "", container);
      li.dataset.fileName = entry.name;
      const row = node("div", "", li);
      row.className = "repo-nav-row";
      if (entry.kind === "tree") {
        const toggle = node("button", "", row);
        toggle.type = "button"; toggle.append(repoIcon("chevron-right"));
        toggle.setAttribute("aria-label", "Expand " + entry.name);
        toggle.setAttribute("aria-expanded", "false");
        const children = node("ul", "", li);
        children.hidden = true;
        let loaded = false;
        async function expand(open) {
          toggle.disabled = true;
          try {
            if (open && !loaded) { await directory(children, itemPath); loaded = true; }
            children.hidden = !open;
            toggle.setAttribute("aria-expanded", String(open));
          } finally { toggle.disabled = false; }
        }
        toggle.onclick = () => run(() => expand(children.hidden));
        if (currentPath === itemPath || currentPath.startsWith(itemPath + "/")) await expand(true);
      }
      const target = link(row, entry.name, viewUrl(itemPath, entry.kind === "blob"));
      target.dataset.testid = "file-row";
      target.prepend(repoIcon(repoEntryIcon(entry)));
      if (currentPath === itemPath) row.setAttribute("aria-current", "page");
    }
  }
  await directory(menu, "");
  search.onclick = () => byId("find-file").click();
  search.oninput = () => {
    byId("find-file").click();
    byId("find-file-query").value = search.value;
    byId("find-file-query").dispatchEvent(new Event("input"));
  };
}

function repoFinder() {
  const dialog = byId("find-file-dialog"), query = byId("find-file-query"), results = byId("find-file-results");
  let entries;
  query.oninput = () => {
    results.replaceChildren();
    const text = query.value.trim().toLowerCase();
    for (const file of (entries || []).filter(e => e.type === "blob" && e.path.toLowerCase().includes(text)).slice(0,100)) {
      link(node("li", "", results), file.path, viewUrl(file.path, true));
    }
  };
  byId("find-file").onclick = () => run(async () => {
    if (!dialog.open) dialog.showModal();
    query.focus();
    if (!entries) {
      const list = [];
      let page = "1";
      while (page) {
        const response = await requestApi(projectApi + "/repository/tree?" + new URLSearchParams({page,per_page:100,recursive:true,ref:currentRef}));
        if (!response.ok) throw new Error("Could not list repository files (" + response.status + ")");
        list.push(...await response.json());
        page = response.headers.get("x-next-page");
      }
      entries = list;
    }
    query.dispatchEvent(new Event("input"));
  });
  document.addEventListener("keydown", event => {
    if (event.key === "t" && !event.ctrlKey && !event.metaKey && !event.altKey && !event.target.closest("input,select,textarea,[contenteditable=true],dialog")) {
      event.preventDefault(); byId("find-file").click();
    }
  });
}

async function repositoryView(info) {
  ({getIconForFile:repositoryFileIcon} = await import("/assets/repository/file-icons.js"));
  const isHistory = params.get("view") === "history";
  const edit = params.get("view") === "edit-file";
  const isEditor = edit || params.get("view") === "new-file";
  const isBlob = params.get("view") === "file";
  const overview = !repositoryPath && !currentPath && !params.has("ref");
  document.body.classList.add(overview ? "repository-overview" : "repository-browser");
  if (currentRef === "HEAD" && info.default_branch) currentRef = "refs/heads/" + info.default_branch;
  const refs = await json(endpoint + "/refs");
  if (!refs.length && !repositoryPath) currentRef = "HEAD";
  const ui = await loadGitLabUI("repository");
  repoRefMenu(ui, info, refs.length > 0);
  repoCrumbs();
  repoClone(ui, info, refs.length > 0, !isBlob && !isEditor && !isHistory);
  repoFinder();
  const heading = byId("tree-title");
  heading.textContent = currentPath.split("/").at(-1) || repoText("Files","Файлы");
  if (!overview) heading.prepend(repoIcon(isBlob ? repoEntryIcon({name:heading.textContent}) : "folder"));
  if (overview) {
    const name = byId("project-name");
    name.parentElement.hidden = false;
    name.dataset.testid = "project-name-content";
    name.textContent = info.name;
    const avatar = node("span", info.name[0].toUpperCase());
    avatar.className = "repo-project-avatar";
    name.prepend(avatar); name.append(repoIcon(info.visibility === "public" ? "earth" : "lock"));
  }
  if (isEditor) {
    await repoEditor(info, edit);
    return;
  }
  if (isHistory) {
    heading.textContent = repoText("Commits", "Коммиты");
    byId("tree-table-wrap").hidden = true;
    byId("repository-history").open = true;
    document.body.classList.add("repository-commits");
    await repositoryHistory();
    return;
  }
  const writerRef = !refs.length ? "refs/heads/" + info.default_branch : currentRef;
  repoEditActions(info, writerRef, isBlob);
  if (isBlob) byId("repo-clone").hidden = true;
  let view;
  if (isBlob) {
    view = await json(apiUrl("file", currentPath));
    await repoBlob(view);
  } else {
    view = await json(apiUrl("tree", currentPath));
    await repoRows(ui, view, info);
  }
  byId("copy-permalink").disabled = !view.commit;
  byId("copy-permalink").onclick = () => run(() => navigator.clipboard.writeText(location.origin + viewUrl(currentPath, isBlob, view.commit)));
  const details = byId("repository-history");
  let historyLoaded = false;
  details.ontoggle = () => {
    if (details.open && !historyLoaded) {
      historyLoaded = true;
      run(async () => { try { await repositoryHistory(); } catch (error) { historyLoaded = false; throw error; } });
    }
  };
  if (overview) await Promise.all([repoInfo(info, refs, view), repoHeaderActions(info)]);
  else { repoMobileSidebar(); await repoSidebar(); }
  await repoLastCommit();
}

function repoOperationUrl(kind, path = currentPath, ref = currentRef) {
  return viewUrl(path, false, ref).replace("/-/tree/", "/-/" + kind + "/");
}

function repoEditActions(info, ref, isBlob) {
  if (effectiveLevel(info) < 30 || info.archived || info.marked_for_deletion_on || !ref.startsWith("refs/heads/")) return;
  if (isBlob) {
    byId("edit-file-menu").hidden = false;
    byId("edit-file-link").href = repoOperationUrl("edit", currentPath, ref);
  } else {
    byId("add-file-menu").hidden = false;
    byId("new-file-link").href = repoOperationUrl("new", currentPath, ref);
  }
}

function repoTemplates(name, editor) {
  const types = {".gitlab-ci.yml":"gitlab_ci_ymls", ".gitignore":"gitignores", Dockerfile:"dockerfiles"};
  const menu = byId("template-menu"), input = byId("template-query"), list = byId("template-list");
  let revision = 0;
  name.addEventListener("input", () => {
    revision++;
    menu.open = false;
    menu.hidden = !types[name.value.split("/").at(-1)];
  });
  menu.ontoggle = () => run(async () => {
    if (!menu.open) return;
    const active = ++revision, type = types[name.value.split("/").at(-1)];
    input.value = ""; input.focus(); list.replaceChildren();
    const templates = [];
    let page = "1";
    while (page) {
      const response = await requestApi("/api/v4/templates/" + type + "?" + new URLSearchParams({page, per_page:100}));
      if (!response.ok) throw new Error("Could not load templates");
      templates.push(...await response.json());
      page = response.headers.get("x-next-page");
    }
    if (revision !== active) return;
    const render = () => {
      list.replaceChildren();
      for (const template of templates.filter(t => t.name.toLowerCase().includes(input.value.toLowerCase()))) {
        const row = node("li", "", list);
        row.className = "gl-new-dropdown-item";
        const button = node("button", template.name, row);
        button.type = "button";
        button.onclick = () => run(async () => {
          const data = await json("/api/v4/templates/"+type+"/"+encodeURIComponent(template.key));
          if (revision !== active) return;
          editor.value = data.content;
          editor.textContent = data.content;
          menu.open = false;
          editor.focus();
        });
      }
    };
    input.oninput = render;
    render();
  });
}

async function repoEditor(info, edit) {
  const box = byId("repository-editor"), name = byId("edit-file-name"), editor = byId("edit-contents");
  const form = byId("repo-edit-form"), commit = byId("repo-commit-form"), dialog = byId("repo-commit-dialog");
  const branch = repoShortRef(currentRef);
  document.body.classList.add("repository-editing");
  byId("tree-title").textContent = edit ? "Edit file" : "New file";
  byId("tree-table-wrap").hidden = byId("repository-history").hidden = true;
  if (effectiveLevel(info) < 30 || info.archived || info.marked_for_deletion_on) {
    notice("You do not have permission to edit this repository.");
    return;
  }
  name.readOnly = edit;
  name.value = edit ? currentPath : new URLSearchParams(location.search).get("file_name") || "";
  name.placeholder = (currentPath ? currentPath + "/" : "") + "File name";
  let lastCommit;
  if (edit) {
    const blob = await json(apiUrl("file", currentPath));
    if (blob.text === null) {
      box.hidden = true;
      notice("This file cannot be edited in the browser.");
      return;
    }
    editor.value = blob.text;
    editor.textContent = blob.text;
    const history = await json(endpoint + "/commits?" + new URLSearchParams({ref:blob.commit, path:currentPath, limit:1}));
    lastCommit = history[0].id;
  } else {
    repoTemplates(name, editor);
    name.dispatchEvent(new Event("input"));
  }
  byId("edit-message").value = edit ? "Update " + currentPath.split("/").at(-1) : "Add new file";
  byId("edit-branch").value = branch;
  byId("edit-cancel").onclick = () => dialog.close();
  form.onsubmit = event => {
    event.preventDefault();
    byId("editor-error").hidden = true;
    dialog.showModal();
  };
  commit.onsubmit = event => {
    event.preventDefault();
    run(async () => {
      const button = commit.querySelector("button[type=submit]");
      button.disabled = true;
      try {
        const target = byId("edit-branch").value.trim();
        const filePath = edit ? currentPath : repoPath(currentPath, name.value);
        const body = {branch:target, commit_message:byId("edit-message").value, content:editor.value};
        if (target !== branch) body.start_branch = branch;
        if (lastCommit) body.last_commit_id = lastCommit;
        await sendJson(projectApi + "/repository/files/" + encodeURIComponent(filePath), body, edit ? "PUT" : "POST");
        location.assign(viewUrl(filePath, true, "refs/heads/"+target));
      } catch (error) {
        const display = byId("editor-error"); display.textContent = error.message; display.hidden = false;
      } finally { button.disabled = false; }
    });
  };
  box.hidden = false;
  if (!edit) name.focus();
}

function repoForkAction(slot, info, disabled) {
  const fork = node("button", "", slot);
  fork.type = "button";
  fork.dataset.testid = "fork-button";
  fork.setAttribute("aria-label", repoText("Fork", "Форк"));
  fork.disabled = disabled;
  if (!disabled) fork.onclick = () => { location.href = projectPath + "/-/forks/new"; };
  fork.replaceChildren(repoIcon("fork"), node("span", repoText("Fork", "Форк")));
  node("span", String(info.forks_count || 0), fork).className = "repo-count";
}

async function repoHeaderActions(info) {
  const slot = byId("shell-breadcrumb-actions");
  if (!slot || repositoryLocation.has("guest")) return;
  slot.classList.add("repo-header-actions");
  if (repositoryLocation.has("project-metadata")) {
    repoForkAction(slot, info, true);
    return;
  }
  const star = node("button", "", slot);
  star.type = "button";
  star.disabled = true;
  star.append(repoIcon("star"));
  const starTitle = node("span", "Star", star);
  const stars = node("span", String(info.star_count || 0), star);
  stars.className = "repo-count";
  let starred = false;
  function state(value) {
    starred = value;
    starTitle.textContent = value ? "Unstar" : "Star";
    star.setAttribute("aria-pressed", String(value));
    star.title = value ? "Unstar project" : "Star project";
  }
  repoForkAction(slot, info, false);
  const menu = byId("repo-actions-menu");
  if (effectiveLevel(info) >= 40 && menu.querySelector("#jump-settings") === null) {
    const settings = link(menu.querySelector("div"), repoText("Settings","Настройки"), projectPath+"?view=settings");
    settings.id = "jump-settings";
  }
  if (info.star_count) {
    let page = "1";
    while (page && !starred) {
      const result = await requestApi("/api/v4/projects?" + new URLSearchParams({search:info.path,starred:true,per_page:100,page}));
      if (!result.ok) return;
      starred = (await result.json()).some(project => project.id === info.id);
      page = result.headers.get("x-next-page");
    }
  }
  state(starred);
  star.disabled = false;
  star.onclick = () => run(async () => {
    star.disabled = true;
    try {
      const result = await requestApi(projectApi + (starred ? "/unstar" : "/star"), {method:"POST"});
      if (!result.ok && result.status !== 304) throw new Error("HTTP " + result.status);
      const updated = result.status === 304 ? await json(projectApi) : await result.json();
      stars.textContent = String(updated.star_count);
      state(!starred);
    } finally { star.disabled = false; }
  });
}

function repoMobileSidebar() {
  const toggle = byId("toggle-files");
  toggle.onclick = () => {
    const open = !document.body.classList.contains("repository-files-open");
    document.body.classList.toggle("repository-files-open", open);
    toggle.setAttribute("aria-expanded", String(open));
    if (open) byId("file-search").focus();
  };
}

function repoQuickStarts(info, tree, infoBox) {
  if (effectiveLevel(info) < 30 || info.archived || info.marked_for_deletion_on) return;
  const ref = "refs/heads/" + info.default_branch;
  for (const [label, filename] of [["LICENSE","LICENSE"],["CHANGELOG","CHANGELOG.md"],["CONTRIBUTING","CONTRIBUTING.md"],["CITATION.cff","CITATION.cff"]]) {
    if (tree.entries.some(entry => entry.name.toLowerCase().split(".")[0] === filename.toLowerCase().split(".")[0])) continue;
    const li = node("li", "", infoBox);
    li.append(repoIcon("plus"));
    const url = new URL(repoOperationUrl("new", "", ref), location.origin);
    url.searchParams.set("file_name", filename);
    link(li, "Add " + label, url.pathname + url.search);
  }
}

function commitDiffLines(patch) {
  let oldNumber = 0, newNumber = 0;
  return patch.split(/\n(?!$)/).map(text => {
    text = text.replace(/\n$/, "");
    const hunk = text.match(/^@@ -(\d+)(?:,\d+)? \+(\d+)(?:,\d+)? @@/);
    if (hunk) {
      oldNumber = Number(hunk[1]); newNumber = Number(hunk[2]);
      return {type:"hunk", text};
    }
    switch (text[0]) {
      case "+": return {type:"added", newNumber:newNumber++, text:text.slice(1)};
      case "-": return {type:"removed", oldNumber:oldNumber++, text:text.slice(1)};
      case " ": return {type:"context", oldNumber:oldNumber++, newNumber:newNumber++, text:text.slice(1)};
      default: return {type:"meta", text};
    }
  });
}

function commitDiffRows(lines, parallel) {
  if (!parallel) return lines.map(line => [line]);
  const rows = [];
  let removed = [], added = [];
  function flush() {
    for (let i = 0; i < Math.max(removed.length, added.length); i++) rows.push([removed[i],added[i]]);
    removed = []; added = [];
  }
  for (const line of lines) {
    if (line.type === "removed") removed.push(line);
    else if (line.type === "added") added.push(line);
    else { flush(); rows.push([line,line]); }
  }
  flush();
  return rows;
}

function commitDiffFile(container, file, id, sha, parent, parallel, noteAt) {
  const entry = node("details","",container);
  entry.id = id; entry.className = "commit-file"; entry.open = true;
  const summary = node("summary","",entry);
  node("strong", file.renamed_file ? file.old_path + " → " + file.new_path : file.new_path, summary);
  if (!file.diff) {
    node("p", file.renamed_file ? "File renamed" : "File mode changed", entry);
    return;
  }
  const lines = commitDiffLines(file.diff);
  const delta = node("span","",summary); delta.className = "commit-delta";
  for (const [type,sign] of [["added","+"],["removed","−"]]) {
    const count = lines.filter(line => line.type === type).length;
    if (count) node("span", sign + count, delta).className = type;
  }
  const path = file.deleted_file ? file.old_path : file.new_path;
  const view = link(summary, repoText("View file","Открыть файл"), viewUrl(path, true, file.deleted_file ? parent : sha));
  view.className = "commit-source-link";
  if (file.diff.startsWith("GIT binary patch")) {
    node("p",repoText("Binary file","Двоичный файл"),entry); return;
  }
  const viewport = node("div","",entry); viewport.className = "commit-diff-scroll";
  const table = node("table","",viewport); table.setAttribute("aria-label",path);
  const body = node("tbody","",table);
  const rows = commitDiffRows(lines,parallel);
  const more = node("button",repoText("Show more lines","Показать ещё строки"),entry);
  more.type = "button"; let offset = 0;
  function lineNumber(row, line, side) {
    const number = line?.[side === "old" ? "oldNumber" : "newNumber"];
    const cell = node("td",number ?? "",row);
    cell.className = "commit-line-no";
    if (noteAt && number && line.type === (side === "old" ? "removed" : "added")) {
      cell.replaceChildren();
      const button = node("button",number,cell);
      button.type = "button"; button.title = "Comment on " + side + " line " + number;
      button.setAttribute("aria-label", button.title);
      button.onclick = () => noteAt({path:file.new_path, line:number, line_type:side});
    }
    return cell;
  }
  function append() {
    const fragment = document.createDocumentFragment();
    for (const pair of rows.slice(offset,offset + 300)) {
      const row = node("tr","",fragment);
      if (!parallel) {
        const [line] = pair;
        row.className = line.type;
        lineNumber(row,line,"old"); lineNumber(row,line,"new");
        node("td",line.text,row).className = "commit-line-text";
      } else {
        for (const [index,line] of pair.entries()) {
          lineNumber(row,line,index === 0 ? "old" : "new").classList.add(line?.type || "empty");
          node("td",line?.text ?? "",row).className = "commit-line-text " + (line?.type || "empty");
        }
      }
    }
    body.append(fragment); offset += 300;
    more.hidden = offset >= rows.length;
  }
  more.onclick = append; append();
}

async function commitReferences(api) {
  for (const [kind, id, label, empty] of [
    ["branch","commit-branches",repoText("Branches","Ветки"),repoText("No related branches found","Связанных веток нет")],
    ["tag","commit-tags",repoText("Tags","Теги"),repoText("No related tags found","Связанных тегов нет")],
  ]) {
    const box = byId(id);
    box.append(repoIcon(kind === "branch" ? "branch" : "tag"));
    const title = node("span",label,box);
    let page = "1";
    const more = node("button",repoText("Show more","Показать ещё"),box);
    more.type = "button"; more.hidden = true;
    async function next() {
      const response = await requestApi(api + "/refs?" + new URLSearchParams({type:kind,per_page:20,page}));
      if (!response.ok) throw new Error("HTTP " + response.status);
      const refs = await response.json();
      if (!refs.length && page === "1") title.textContent = empty;
      for (const ref of refs) {
        const full = (kind === "branch" ? "refs/heads/" : "refs/tags/") + ref.name;
        const anchor = link(box,ref.name,viewUrl("",false,full));
        anchor.className = "commit-ref"; box.insertBefore(anchor,more);
      }
      page = response.headers.get("x-next-page"); more.hidden = !page;
    }
    more.onclick = () => run(async () => { more.disabled = true; try { await next(); } finally { more.disabled = false; } });
    await next();
  }
}

async function showCommitDetail(sha, info) {
  document.body.classList.add("repository-browser","repository-commit");
  const api = projectApi + "/repository/commits/" + encodeURIComponent(sha);
  const commit = await json(api);
  const url = projectPath + "/-/commit/" + commit.id;
  const meta = byId("commit-meta");
  node("strong",repoText("Commit","Коммит"),meta);
  node("strong",commit.short_id,meta).dataset.testid = "commit-sha-content";
  const copy = node("button","",meta); copy.type = "button"; copy.title = repoText("Copy commit SHA","Копировать SHA коммита"); copy.setAttribute("aria-label",copy.title);
  copy.append(repoIcon("copy-to-clipboard")); copy.onclick = () => run(() => navigator.clipboard.writeText(commit.id));
  node("span",repoText("authored","создан"),meta); repoTime(meta,commit.authored_date);
  node("span",repoText("by","автор"),meta); node("strong",commit.author_name,meta).title = commit.author_email;
  if (commit.author_email !== commit.committer_email || commit.author_name !== commit.committer_name) {
    node("span",repoText("Committed by","Записал"),meta); node("strong",commit.committer_name,meta).title = commit.committer_email;
    repoTime(meta,commit.committed_date);
  }
  byId("commit-browse").href = viewUrl("",false,commit.id);
  byId("commit-options").querySelector("summary").append(repoIcon("chevron-down"));
  byId("commit-patch").href = url + ".patch"; byId("commit-diff").href = url + ".diff";
  byId("commit-title").textContent = commit.title;
  document.title = commit.title + " (" + commit.short_id + ") · Commits · " + parts.map(decodeURIComponent).join(" / ");
  const description = commit.message.startsWith(commit.title) ? commit.message.slice(commit.title.length).replace(/^\s+/,"") : commit.message;
  if (description) { byId("commit-message").textContent = description; byId("commit-message").hidden = false; }
  const parents = byId("commit-parents");
  parents.append(repoIcon("commit"), document.createTextNode(commit.parent_ids.length === 1 ? "parent" : "parents"));
  for (const parent of commit.parent_ids) link(parents,parent.slice(0,8),projectPath + "/-/commit/" + parent);
  if (commit.last_pipeline?.web_url) {
    const pipeline = byId("commit-pipeline"); pipeline.hidden = false; pipeline.append(repoIcon("pipeline"));
    link(pipeline,"Pipeline #" + commit.last_pipeline.id,commit.last_pipeline.web_url);
    node("span",commit.last_pipeline.status,pipeline);
  }
  const notes = commitNotes(api, commit, info);
  const list = byId("commit-file-list"), files = [], contents = byId("commit-files");
  const filter = byId("commit-filter"); const layout = byId("commit-layout");
  const more = byId("commit-more"); let nextPage = "1", total = 0;
  const toggle = byId("commit-toggle-files");
  toggle.append(repoIcon("file-tree")); toggle.onclick = () => {
    const aside = byId("commit-file-tree");
    aside.hidden = !aside.hidden;
    byId("commit-diff-layout").classList.toggle("without-tree",aside.hidden);
    toggle.setAttribute("aria-expanded",String(!aside.hidden));
  };
  function menu() {
    list.replaceChildren();
    for (const [i,file] of files.entries()) {
      if (!file.new_path.toLowerCase().includes(filter.value.trim().toLowerCase())) continue;
      link(node("li","",list),file.new_path,"#commit-file-" + i).dataset.testid = "file-row";
    }
  }
  function appendFile(file, i) {
    commitDiffFile(contents,file,"commit-file-" + i,commit.id,commit.parent_ids[0],layout.value === "parallel",notes.at);
  }
  layout.onchange = () => { contents.replaceChildren(); files.forEach(appendFile); };
  filter.oninput = menu;
  async function load() {
    const response = await requestApi(api + "/diff?" + new URLSearchParams({per_page:20,page:nextPage}));
    if (!response.ok) throw new Error("HTTP " + response.status);
    const result = await response.json();
    for (const file of result) { appendFile(file,files.length); files.push(file); }
    total = Number(response.headers.get("x-total") || files.length);
    nextPage = response.headers.get("x-next-page"); more.hidden = !nextPage;
    byId("commit-file-count").textContent = total;
    const stats = byId("commit-stats");
    stats.replaceChildren(); stats.append(repoIcon("doc-text"),document.createTextNode(total + (total === 1 ? " file" : " files")));
    if (commit.stats.additions) node("strong","+" + commit.stats.additions,stats).className = "added";
    if (commit.stats.deletions) node("strong","−" + commit.stats.deletions,stats).className = "removed";
    if (!total) node("p",repoText("This commit has no changes.","В этом коммите нет изменений."),contents);
    menu();
  }
  more.onclick = () => run(async () => { more.disabled = true; try { await load(); } finally { more.disabled = false; } });
  byId("commit-view").hidden = false;
  await Promise.all([commitReferences(api),load(),notes.load()]);
}

function commitNotes(api, commit, project) {
  const form = byId("commit-note-form"), textarea = byId("commit-note-body");
  const comments = byId("commit-notes"), more = byId("commit-notes-more");
  const position = byId("commit-note-position"), error = byId("commit-note-error");
  const writable = !repositoryLocation.has("guest") && !project.archived && !project.marked_for_deletion_on;
  let selection = null, next = "1";
  byId("commit-discussion").dataset.uploadProject = String(project.id);

  async function append(note) {
    const entry = node("article","",comments); entry.className = "commit-note";
    const header = node("header","",entry);
    if (note.author.avatar_url) {
      const avatar = node("img","",header); avatar.alt = ""; avatar.width = avatar.height = 24; avatar.src = note.author.avatar_url;
    }
    link(header,note.author.name,note.author.web_url);
    node("span","@" + note.author.username,header); repoTime(header,note.created_at);
    if (note.path && note.line) {
      const revision = note.line_type === "old" ? commit.parent_ids[0] : commit.id;
      link(header,note.path + ":" + note.line,viewUrl(note.path,true,revision) + "#L" + note.line);
    }
    const body = node("div",note.note,entry); body.className = "commit-note-body";
    if (typeof workProse === "function") await workProse(body,note.note);
    else await renderProjectMarkdown(body,note.note,new URL(viewUrl("README.md",true,commit.id),location.origin));
  }
  async function load() {
    const response = await requestApi(api + "/comments?" + new URLSearchParams({per_page:20,page:next}));
    if (!response.ok) throw new Error("HTTP " + response.status);
    for (const note of await response.json()) await append(note);
    next = response.headers.get("x-next-page"); more.hidden = !next;
  }
  function choose(line) {
    selection = line;
    position.hidden = !line;
    position.querySelector("span").textContent = line ? line.path + ":" + line.line + " (" + line.line_type + ")" : "";
    textarea.focus();
  }
  more.onclick = () => run(async () => { more.disabled = true; try { await load(); } finally { more.disabled = false; } });
  if (writable) {
    form.hidden = false;
    if (typeof mountProjectMarkdownEditor === "function") mountProjectMarkdownEditor(textarea,repoText("Comment","Комментарий"));
    position.querySelector("button").onclick = () => choose(null);
    form.onsubmit = async event => {
      event.preventDefault();
      const submit = byId("commit-note-submit"); submit.disabled = true; error.hidden = true;
      try {
        const response = await sendJson(api + "/comments",{note:textarea.value, ...selection});
        const note = await response.json();
        // When older notes are paginated, the new note belongs on the last page.
        // Reload the first page instead of creating a duplicate when that page is later fetched.
        if (next) { comments.replaceChildren(); next = "1"; await load(); }
        else await append(note);
        textarea.value = ""; textarea.dispatchEvent(new Event("input",{bubbles:true}));
        choose(null);
      } catch (err) { error.textContent = err.message; error.hidden = false; }
      finally { submit.disabled = false; }
    };
  }
  return {load, at:writable ? choose : null};
}
