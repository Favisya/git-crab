"use strict";

function reviewText(english, russian) {
  return document.documentElement.lang.startsWith("ru") ? russian : english;
}

function reviewPath(iid = "") {
  return projectPath + "/-/merge_requests" + (iid ? "/" + iid : "");
}

function mrElement(tag, parent, text, className) {
  const el = node(tag, text || "", parent);
  if (className) el.className = className;
  return el;
}

function mrButton(parent, text, onClick, className) {
  const el = mrElement("button", parent, text, className);
  el.type = "button";
  el.onclick = onClick;
  return el;
}

function mrHeading(container, text) {
  const h1 = mrElement("h1", container, text, "mr-heading");
  h1.dataset.testid = "page-heading";
  document.title = text + " · " + namespacePath + " / " + projectName;
}

function mrRelativeTime(timestamp) {
  const seconds = Math.max(0, (Date.now() - new Date(timestamp).getTime()) / 1000);
  const ranges = [["year", 31536000], ["month", 2592000], ["day", 86400], ["hour", 3600], ["minute", 60], ["second", 1]];
  const [unit, divisor] = ranges.find(([, scale]) => seconds >= scale) || ranges.at(-1);
  return new Intl.RelativeTimeFormat(document.documentElement.lang).format(-Math.floor(seconds / divisor), unit);
}

function mrActionArea(root) {
  return byId("shell-breadcrumb-actions") || mrElement("div", root, "", "mr-action-bar");
}

function mrLink(parent, text, url, cls) {
  const result = link(parent, text, url);
  if (cls) result.className = cls;
  return result;
}

function mrListUrl(changes) {
  const search = new URLSearchParams(location.search);
  for (const [key, value] of Object.entries(changes)) {
    if (value === "") search.delete(key);
    else search.set(key, value);
  }
  return reviewPath() + (search.size ? "?" + search : "");
}

async function mrPageList(project) {
  const root = byId("ce-merge-requests");
  root.hidden = false;
  document.title = reviewText("Merge requests", "Запросы на слияние") + " · " + project.path_with_namespace;
  const allowed = effectiveLevel(project) >= 30 && !project.archived && !project.marked_for_deletion_on;
  const actions = mrActionArea(root);
  if (allowed) {
    const create = mrLink(actions, reviewText("New merge request","Новый запрос на слияние"), reviewPath("new"), "mr-button mr-primary mr-compact");
    create.dataset.testid = "new-merge-request-button";
  }
  const states = [
    ["opened", reviewText("Open","Открытые")], ["merged", reviewText("Merged","Слитые")],
    ["closed", reviewText("Closed","Закрытые")], ["all", reviewText("All","Все")]
  ];
  const tabs = mrElement("div", root, "", "mr-tabs");
  const state = states.some(([s]) => s === params.get("state")) ? params.get("state") : "opened";
  const selected = new URLSearchParams();
  for (const key of ["search", "labels", "assignee_id", "reviewer_id", "reviewer_username", "draft"]) {
    if (params.get(key)) selected.set(key, params.get(key));
  }
  const tabLinks = states.map(([value, label]) => {
    const tab = mrLink(tabs, label+" ", mrListUrl({state:value, page:""}));
    if (value === state) tab.setAttribute("aria-current", "page");
    return mrElement("span", tab, "", "mr-counter");
  });
  const filter = mrElement("form", root, "", "mr-search-bar");
  const options = mrElement("details", filter, "", "mr-filter-options");
  const summary = mrElement("summary", options, "☷");
  summary.setAttribute("aria-label", reviewText("Filter options", "Параметры фильтра"));
  const menu = mrElement("div", options, "", "mr-popover");
  const labels = document.createElement("input");
  labels.value = selected.get("labels") || "";
  mrFormLabel(menu, reviewText("Labels", "Метки для поиска"), labels);
  const draft = document.createElement("select");
  for (const [value, title] of [["", reviewText("Any","Все")],["true",reviewText("Yes","Да")],["false",reviewText("No","Нет")]]) draft.add(new Option(title,value));
  draft.value = selected.get("draft") || "";
  mrFormLabel(menu, reviewText("Draft", "Черновик"), draft);
  const members = repositoryLocation.has("listing-readonly") ? [] : await mrAll(projectApi + "/members/all");
  function personFilter(param, label) {
    const input = document.createElement("select");
    for (const [value, title] of [
      ["",reviewText("Any","Все")],["Any",reviewText("Assigned","Назначен")],["None",reviewText("Unassigned","Не назначен")]
    ]) input.add(new Option(title,value));
    for (const member of members) input.add(new Option(member.username,member.id));
    input.value = selected.get(param) || "";
    mrFormLabel(menu, label, input);
    return input;
  }
  const assignee=personFilter("assignee_id",reviewText("Assignee","Фильтр по исполнителю запроса"));
  const reviewer=personFilter("reviewer_id",reviewText("Reviewer","Рецензент"));
  mrElement("button",menu,reviewText("Apply","Найти запросы"));
  const search = mrElement("input", filter);
  search.type = "search";
  search.value = selected.get("search") || "";
  search.setAttribute("aria-label", reviewText("Search merge requests","Поиск запросов на слияние"));
  search.placeholder = reviewText("Search or filter results…","Поиск или фильтрация результатов…");
  search.dataset.testid = "filtered-search-term-input";
  const searchButton = mrElement("button", filter, "⌕");
  searchButton.setAttribute("aria-label", reviewText("Search","Искать"));
  searchButton.dataset.testid = "search-button";
  filter.onsubmit = e => {
    e.preventDefault();
    location.href = mrListUrl({search:search.value.trim(), labels:labels.value.trim(), assignee_id:assignee.value,reviewer_id:reviewer.value,reviewer_username:"", draft:draft.value, page:""});
  };
  const sort = mrElement("select", filter);
  sort.setAttribute("aria-label", reviewText("Sort by","Сортировать по"));
  sort.add(new Option(reviewText("Created date","Дата создания"), "created_at"));
  sort.add(new Option(reviewText("Updated date","Дата обновления"), "updated_at"));
  sort.add(new Option(reviewText("Title","Заголовок"), "title"));
  sort.value = ["title","updated_at"].includes(params.get("order_by")) ? params.get("order_by") : "created_at";
  sort.onchange = () => { location.href = mrListUrl({order_by:sort.value, page:""}); };
  const direction = params.get("sort") === "asc" ? "asc" : "desc";
  const directionButton = mrButton(filter, direction === "desc" ? "↓" : "↑", () => {
    location.href = mrListUrl({sort:direction === "asc" ? "desc" : "asc", page:""});
  });
  directionButton.setAttribute("aria-label", reviewText("Reverse sort order","Изменить порядок сортировки"));
  const counts = states.map(async ([value], i) => {
    const query = new URLSearchParams(selected);
    query.set("state", value);
    query.set("per_page", "1");
    const response = await requestApi(projectApi + "/merge_requests?" + query);
    if (response.ok) tabLinks[i].textContent = response.headers.get("X-Total") || "";
  });
  const page = /^\d+$/.test(params.get("page") || "") ? Math.max(1, Number(params.get("page"))) : 1;
  const size = [20, 50, 100].includes(Number(params.get("per_page"))) ? Number(params.get("per_page")) : 20;
  selected.set("page", page);
  selected.set("per_page", size);
  selected.set("state", state);
  selected.set("order_by", sort.value);
  selected.set("sort", direction);
  const response = await requestApi(projectApi + "/merge_requests?" + selected);
  if (!response.ok) throw new Error("HTTP " + response.status);
  const items = await response.json();
  const list = mrElement("ul", root, "", "mr-results");
  for (const mr of items) {
    const row = mrElement("li", list);
    mrLink(row, mr.title, mr.web_url, "mr-result-title");
    const age = mrRelativeTime(mr.created_at);
    mrElement("small", row, "!" + mr.iid + " · " + reviewText("created ", "создан ") + age +
      reviewText(" by ", " · ") + mr.author.name);
    if (mr.updated_at) mrElement("small", row, reviewText("updated ", "обновлён ") + mrRelativeTime(mr.updated_at), "mr-updated");
    for (const label of mr.labels) mrLink(row, label, mrListUrl({labels:label, page:""}), "mr-label");
  }
  if (!items.length) {
    const empty = mrElement("div", root, "", "mr-empty");
    empty.dataset.testid = "issuable-empty-state";
    const filtered = ["search","labels","assignee_id","draft"].some(key => params.has(key));
    const illustration = mrElement("img",empty);
    illustration.src = "/assets/reviews/empty-merge-requests-md.svg";
    illustration.alt = ""; illustration.width = 144; illustration.height = 144;
    const title = filtered ? reviewText("No results found", "Ничего не найдено")
      : reviewText("There are no "+(state === "opened" ? "open " : state === "all" ? "" : state+" ")+"merge requests", "Запросов пока нет.");
    mrElement("h2", empty, title);
    if (allowed) mrLink(empty, reviewText("Create merge request", "Создать запрос на слияние"), reviewPath("new"), "mr-button mr-primary");
  }
  const footer = mrElement("div", root, "", "mr-page-footer");
  if (page > 1) mrLink(footer, reviewText("Previous","Назад"), mrListUrl({page:page-1}), "mr-button");
  if (response.headers.get("X-Next-Page")) mrLink(footer, reviewText("Next","Далее"), mrListUrl({page:page+1}), "mr-button");
  const perPage = mrElement("select", footer);
  perPage.setAttribute("aria-label", reviewText("Items per page","Элементов на странице"));
  for (const n of [20,50,100]) perPage.add(new Option(reviewText("Show "+n+" items", "Показать "+n+" элементов"), n));
  perPage.value = String(size);
  perPage.onchange = () => {location.href = mrListUrl({per_page:perPage.value, page:""});};
  await Promise.all(counts);
}

// A searchable listbox is also used for branches that contain slashes or spaces.
function mrChooser(parent, opts) {
  const group = mrElement("div", parent, "", "mr-chooser");
  if (opts.containerTest) group.dataset.testid = opts.containerTest;
  const trigger = mrButton(group, "", () => {
    popup.hidden = !popup.hidden;
    trigger.setAttribute("aria-expanded", String(!popup.hidden));
    if (!popup.hidden) {
      search.value = "";
      render();
      search.focus();
    }
  });
  trigger.setAttribute("aria-haspopup", "listbox");
  trigger.setAttribute("aria-expanded", "false");
  if (opts.test) trigger.dataset.testid = opts.test;
  if (opts.side) trigger.dataset.qaCompareSide = opts.side;
  const popup = mrElement("div", group, "", "mr-popover");
  popup.hidden = true;
  const search = mrElement("input", popup);
  search.type = "search";
  search.placeholder = reviewText("Search","Поиск");
  search.setAttribute("aria-label", search.placeholder);
  const list = mrElement("ul", popup);
  list.setAttribute("role", "listbox");
  function close() {popup.hidden = true; trigger.setAttribute("aria-expanded","false");}
  function render() {
    const query = search.value.toLocaleLowerCase();
    list.replaceChildren();
    for (const option of opts.options().filter(o => o.label.toLocaleLowerCase().includes(query))) {
      const item = mrElement("li", list, "", "gl-new-dropdown-item");
      item.setAttribute("role","option");
      item.setAttribute("aria-selected",String(opts.selected(option.value)));
      mrButton(item, option.label, () => {
        opts.choose(option.value);
        render();
        if (!opts.multiple) {close(); trigger.focus();}
      });
    }
    trigger.textContent = opts.caption();
  }
  search.oninput = render;
  group.onkeydown = e => {
    if (e.key === "Escape") {close(); trigger.focus();}
    if (e.key === "ArrowDown" && e.target === search) {
      e.preventDefault(); list.querySelector("button")?.focus();
    }
  };
  group.addEventListener("focusout", e => { if (!group.contains(e.relatedTarget)) close(); });
  render();
  return render;
}

async function mrAll(url) {
  const items = [];
  for (let page = "1"; page;) {
    const address = new URL(url, location.origin);
    address.searchParams.set("per_page", 100);
    address.searchParams.set("page", page);
    const response = await requestApi(address);
    if (!response.ok) throw new Error("HTTP " + response.status);
    items.push(...await response.json());
    page = response.headers.get("X-Next-Page");
  }
  return items;
}

async function mrBranches(project) {
  const root = "/api/projects/" + encodeURIComponent(project.namespace.full_path) + "/" + encodeURIComponent(project.path);
  return (await json(root + "/repository/refs")).filter(r => r.startsWith("refs/heads/")).map(r => r.slice(11));
}

function mrBranchQuery(sourceProject, source, targetProject, target) {
  return new URLSearchParams({
    "merge_request[source_project_id]":sourceProject, "merge_request[source_branch]":source,
    "merge_request[target_project_id]":targetProject, "merge_request[target_branch]":target
  });
}

async function mrComparePage(project, root) {
  const sourceBranches = await mrBranches(project);
  const targets = [project];
  if (project.forked_from_project) targets.push(await json("/api/v4/projects/" + project.forked_from_project.id));
  let targetProject = targets.at(-1);
  let targetBranches = targetProject.id === project.id ? sourceBranches : await mrBranches(targetProject);
  let source = "", target = targetProject.default_branch || targetBranches[0] || "";
  const columns = mrElement("div", root, "", "mr-compare-columns");
  const renderers = [];
  function side(title, type) {
    const section = mrElement("section", columns);
    mrElement("h2", section, title);
    const controls = mrElement("div", section, "", "mr-compare-choices");
    const select = mrElement("select", controls);
    select.setAttribute("aria-label", title+" · "+reviewText("project","проект"));
    for (const candidate of (type === "source" ? [project] : targets)) select.add(new Option(candidate.path_with_namespace, candidate.id));
    if (type === "target") {
      select.value = String(targetProject.id);
      select.onchange = () => run(async () => {
        const next = targets.find(item => String(item.id) === select.value);
        const branches = next.id === project.id ? sourceBranches : await mrBranches(next);
        if (String(next.id) !== select.value) return;
        targetProject = next; targetBranches = branches; target = next.default_branch || branches[0] || "";
        refresh();
      });
    }
    const options = () => (type === "source" ? sourceBranches : targetBranches).map(value => ({label:value, value}));
    const current = () => type === "source" ? source : target;
    renderers.push(mrChooser(controls, {
      options, side:type, test:"compare-dropdown", selected:v => v === current(),
      caption:() => current() || (type === "source" ? reviewText("Select source branch","Выбрать исходную ветку") : reviewText("Select target branch","Выбрать целевую ветку")),
      choose:v => {if (type === "source") source=v; else target=v; refresh();}
    }));
    return mrElement("p", section, "", "mr-branch-note");
  }
  const sourceNote = side(reviewText("Source branch","Исходная ветка"), "source");
  side(reviewText("Target branch","Целевая ветка"), "target");
  const go = mrButton(root, reviewText("Compare branches and continue","Сравнить ветки и продолжить"), () => {
    location.href = reviewPath("new") + "?" + mrBranchQuery(project.id,source,targetProject.id,target);
  }, "mr-primary");
  go.dataset.testid = "compare-branches-button";
  function refresh() {
    sourceNote.textContent = source ? "" : reviewText("Select a branch to compare","Выберите ветку для сравнения");
    go.disabled = !source || !target || (targetProject.id === project.id && source === target);
    renderers.forEach(render => render());
  }
  refresh();
}

function mrFormLabel(form, text, element) {
  const label = mrElement("label", form, text, "mr-form-label");
  label.append(element);
}

async function mrSubmitPage(project, root, source, target, targetId) {
  const destination = String(project.id) === targetId ? project : await json("/api/v4/projects/" + encodeURIComponent(targetId));
  const otherProject = destination.id !== project.id;
  const query = new URLSearchParams({from:target,to:source});
  if (otherProject) query.set("from_project_id", destination.id);
  const comparison = await json(projectApi + "/repository/compare?" + query);
  const existing = new URLSearchParams({state:"opened",source_branch:source,target_branch:target});
  const destinationApi = "/api/v4/projects/" + destination.id;
  const alreadyOpen = (await mrAll(destinationApi + "/merge_requests?" + existing)).find(mr => mr.source_project_id === project.id);
  if (alreadyOpen) {
    const message = mrElement("p", root, reviewText("There is already an open merge request for this source branch. ", "Для этой ветки уже есть открытый запрос на слияние. "), "mr-notice");
    mrLink(message, "!" + alreadyOpen.iid + " " + alreadyOpen.title, alreadyOpen.web_url);
    return;
  }
  const branchInfo = mrElement("p", root, reviewText("From ", "Из "), "mr-branch-summary");
  mrElement("code", branchInfo, (otherProject ? project.path_with_namespace + ":" : "") + source);
  branchInfo.append(reviewText(" into ", " в "));
  mrElement("code", branchInfo, (otherProject ? destination.path_with_namespace + ":" : "") + target);
  mrLink(branchInfo, reviewText("Change branches","Изменить ветки"), reviewPath("new"));
  const initialTitle=comparison.commits.length===1 ? comparison.commits[0].title :
    source.replaceAll(/[-_]/g," ").replace(/^./,c=>c.toLocaleUpperCase());
  await mrWriteForm(root,destination,initialTitle,otherProject,{source_branch:source,target_branch:target},null);
  const preview = mrElement("section", root);
  const tabs = mrElement("div", preview, "", "mr-tabs");
  const commits = mrElement("ul", preview, "", "mr-results");
  const changes = mrElement("div", preview);
  const select = which => {
    commits.hidden = which !== "commits"; changes.hidden = which !== "diffs";
    commitButton.setAttribute("aria-selected",String(!commits.hidden));
    diffButton.setAttribute("aria-selected",String(!changes.hidden));
  };
  const commitButton = mrButton(tabs, reviewText("Commits","Коммиты")+" "+comparison.commits.length, () => select("commits"));
  const diffButton = mrButton(tabs, reviewText("Changes","Изменения")+" "+comparison.diffs.length, () => select("diffs"));
  diffButton.dataset.testid = "diffs-tab";
  if (!comparison.commits.length) mrElement("li", commits, reviewText("There are no commits yet.","Пока нет коммитов."));
  for (const commit of comparison.commits) mrLink(mrElement("li",commits), commit.title, commit.web_url);
  for (const file of comparison.diffs) {
    const details = mrElement("details", changes);
    mrElement("summary", details, file.new_path);
    mrElement("pre", details, file.diff, "mr-patch");
  }
  select("commits");
}

async function mrWriteForm(root,destination,initialTitle,otherProject,branches,mr,selectedTarget,titleOnly=false) {
  const form = mrElement("form", root, "", "mr-new-form");
  form.dataset.uploadProject = destination.id;
  const title = document.createElement("input");
  title.name = "title"; title.required = true; title.maxLength = 255;
  title.dataset.testid = "issuable-form-title-field";
  title.value = initialTitle;
  mrFormLabel(form, reviewText("Title (required)", "Название запроса"), title);
  function check(text, name, checked) {
    const label = mrElement("label", form, "", "mr-check");
    const input = mrElement("input", label);
    input.type = "checkbox"; input.name = name; input.checked = checked;
    label.append(" " + text);
    return input;
  }
  let draft, description;
  if (!titleOnly) {
    draft = check(reviewText("Mark as draft", "Черновик запроса"), "draft", mr?.draft || false);
    mrElement("small", form, reviewText("Drafts cannot be merged until marked ready.", "Черновики нельзя слить, пока они не отмечены как готовые."), "mr-help");
    description = document.createElement("textarea");
    description.name = "description"; description.maxLength = 65536;
    description.value = mr?.description || "";
    description.dataset.testid = "issuable-form-description-field";
    mrFormLabel(form, reviewText("Description", "Описание запроса"), description);
    mountProjectMarkdownEditor(description, reviewText("Description", "Описание запроса"));
  }

  const initialAssignee=mr?.assignee?.id || 0, initialReviewer=mr?.reviewers?.[0]?.id || 0, initialMilestone=mr?.milestone?.id || 0;
  let assignee=initialAssignee, reviewer=initialReviewer, milestone=initialMilestone;
  const labels=new Set(mr?.labels || []);
  const destinationApi="/api/v4/projects/"+destination.id;
  if (!titleOnly && effectiveLevel(destination) >= 30) {
    const [members, milestones, allLabels, me] = await Promise.all([
      mrAll(destinationApi + "/members/all"), mrAll(destinationApi + "/milestones?state=active"),
      mrAll(destinationApi + "/labels"), json("/api/v4/user")
    ]);
    const metadata = mrElement("div", form, "", "mr-metadata-fields");
    const assignField = mrElement("div", metadata);
    mrElement("strong", assignField, reviewText("Assignee","Исполнитель"));
    const refreshAssignee = mrChooser(assignField, {
      options:() => [{label:reviewText("Unassigned","Без исполнителя"), value:0}].concat(members.map(m => ({label:m.name, value:m.id}))),
      selected:v => v === assignee, choose:v => {assignee=v;},
      caption:() => members.find(m => m.id === assignee)?.name || reviewText("Select assignee","Выбрать исполнителя")
    });
    if (members.some(m => m.id === me.id)) {
      mrButton(assignField, reviewText("Assign to me","Назначить мне"), () => {
        assignee = me.id; refreshAssignee();
      }, "mr-text-button").dataset.testid = "assign-to-me-link";
    }
    const reviewerField=mrElement("div",metadata);
    mrElement("strong",reviewerField,reviewText("Reviewer","Рецензент"));
    mrChooser(reviewerField,{
      options:()=>[{label:reviewText("None","Нет"),value:0},...members.map(u=>({label:u.name,value:u.id}))],
      selected:v=>v===reviewer, choose:v=>{reviewer=v;},
      caption:()=>members.find(u=>u.id===reviewer)?.name || reviewText("Select reviewer","Выбрать рецензента")
    });
    const milestoneField = mrElement("div", metadata);
    mrElement("strong", milestoneField, reviewText("Milestone","Этап"));
    mrChooser(milestoneField, {
      containerTest:"issuable-milestone-dropdown", options:() => [{label:reviewText("None","Без этапа"), value:0}].concat(milestones.map(m => ({label:m.title, value:m.id}))),
      selected:v => v === milestone, choose:v => {milestone=v;},
      caption:() => milestones.find(m => m.id === milestone)?.title || reviewText("Select milestone","Выбрать этап")
    });
    const labelField = mrElement("div", metadata);
    mrElement("strong", labelField, reviewText("Labels","Метки"));
    mrChooser(labelField, {
      test:"issuable-label-dropdown", multiple:true, options:() => allLabels.map(l => ({label:l.name,value:l.name})),
      selected:v => labels.has(v), choose:v => {if (labels.has(v)) labels.delete(v); else labels.add(v);},
      caption:() => [...labels].join(", ") || reviewText("Select labels","Выбрать метки")
    });
  }
  let remove, squash;
  if (!titleOnly) {
    mrElement("strong", form, reviewText("Merge options","Параметры слияния"));
    remove = check(reviewText("Delete source branch when merge request is accepted.", "Удалить исходную ветку при слиянии"), "remove_source_branch", mr?.force_remove_source_branch || false);
    remove.closest("label").hidden = otherProject;
    squash = check(reviewText("Squash commits when merge request is accepted.", "Объединить изменения в один коммит"), "squash", false);
    squashControl(squash,destination.squash_option,mr?.squash ?? destination.squash_option === "default_on");
  }
  const submitButtons = mrElement("div", form, "", "mr-form-buttons");
  const submit = mrElement("button", submitButtons, mr ? reviewText("Save changes","Сохранить изменения") : reviewText("Create merge request","Создать запрос на слияние"), "mr-primary");
  submit.type="submit";
  submit.dataset.testid = mr ? "issuable-save-button" : "issuable-create-button";
  mrLink(submitButtons, reviewText("Cancel","Отмена"), mr?.web_url || reviewPath(), "mr-button");
  form.onsubmit = e => {
    e.preventDefault();
    run(async () => {
      submit.disabled = true;
      try {
        const changes={};
        if (title.value!==(mr?.title ?? null)) changes.title=title.value;
        if (description && description.value!==(mr?.description ?? null)) changes.description=description.value;
        if (draft && draft.checked!==(mr?.draft ?? false)) changes.draft=draft.checked;
        const targetBranch=selectedTarget?.();
        if (mr && targetBranch && targetBranch!==mr.target_branch) changes.target_branch=targetBranch;
        if (squash && !squash.disabled && squash.checked!==(mr?.squash ?? false)) changes.squash=squash.checked;
        if (remove && !otherProject && remove.checked!==(mr?.force_remove_source_branch ?? false)) changes.remove_source_branch=remove.checked;
        if (assignee!==initialAssignee) changes.assignee_id=assignee;
        if (milestone!==initialMilestone) changes.milestone_id=milestone;
        if (reviewer!==initialReviewer) changes.reviewer_ids=reviewer ? [reviewer] : [];
        const addedLabels=[...labels].filter(label=>!mr?.labels.includes(label));
        const removedLabels=(mr?.labels || []).filter(label=>!labels.has(label));
        if (addedLabels.length) changes.add_labels=addedLabels.join(",");
        if (removedLabels.length) changes.remove_labels=removedLabels.join(",");
        if (mr && !Object.keys(changes).length) {location.href=mr.web_url;return;}
        const response = mr
          ? await sendJson(destinationApi+"/merge_requests/"+mr.iid,changes,"PUT")
          : await sendJson(projectApi+"/merge_requests",{...changes,...branches,target_project_id:destination.id});
        location.href = (await response.json()).web_url;
      } finally {submit.disabled = false;}
    });
  };
}

function mrCanEditPage(detail, mr, project) {
  const canEditSameProject = !detail.imported_history && mr.source_project_id===project.id && effectiveLevel(project)>=30;
  return detail.state==="open" && !project.archived && !project.marked_for_deletion_on
    && (detail.can_change_state || canEditSameProject);
}

async function mrEditPage(project,iid) {
  const [detail,mr]=await Promise.all([json(reviewsApi+"/"+iid),json(projectApi+"/merge_requests/"+iid)]);
  const root=byId("ce-merge-requests");
  root.hidden=false;
  mrHeading(root,reviewText("Edit merge request","Изменить запрос на слияние")+" !"+mr.iid);
  if (!mrCanEditPage(detail,mr,project)) {
    mrElement("p",root,reviewText("You do not have permission to edit this merge request.","Редактирование этого запроса недоступно."));
    return;
  }
  document.title=reviewText("Edit","Изменить")+" · "+mr.title+" (!"+mr.iid+")";
  const branches=mrElement("div",root,reviewText("From ","Из "),"mr-branch-summary");
  mrElement("code",branches,mr.source_branch);
  branches.append(reviewText(" into "," в "));
  const otherProject=mr.source_project_id!==project.id;
  const options = !otherProject && effectiveLevel(project)>=30
    ? await mrBranches(project).catch(()=>[]) : [];
  let targetBranch=mr.target_branch;
  if (options.length) {
    mrChooser(branches, {
      test:"merge-request-target-branch-selector",
      options:()=>options.map(branch=>({label:branch,value:branch})),
      selected:branch=>branch===targetBranch,
      choose:branch=>{targetBranch=branch;},
      caption:()=>targetBranch
    });
  } else {
    mrElement("code",branches,targetBranch);
  }
  await mrWriteForm(root,project,mr.title,otherProject,null,mr,()=>targetBranch,!detail.can_change_state);
}

async function mrNewPage(project) {
  const root = byId("ce-merge-requests");
  root.hidden = false;
  mrHeading(root, reviewText("New merge request","Новый запрос на слияние"));
  if (effectiveLevel(project) < 30 || project.archived || project.marked_for_deletion_on) {
    mrElement("p", root, reviewText("You do not have permission to create merge requests in this project.","Недостаточно прав для создания запроса на слияние в этом проекте."));
    return;
  }
  const source = params.get("merge_request[source_branch]");
  const target = params.get("merge_request[target_branch]") || project.default_branch;
  const targetId = params.get("merge_request[target_project_id]") || String(project.id);
  if (source && target) await mrSubmitPage(project, root, source, target, targetId);
  else await mrComparePage(project, root);
}

function mrIcon(name, size = 16) {
  const ns = "http://www.w3.org/2000/svg";
  const icon = document.createElementNS(ns,"svg");
  icon.setAttribute("width",size); icon.setAttribute("height",size);
  icon.setAttribute("class","shell-icon mr-icon"); icon.setAttribute("aria-hidden","true");
  const use = document.createElementNS(ns,"use");
  use.setAttribute("href","/assets/icons-c33971e20f30a791de3ca935bad7098d65eac64b537ff98fed28c2589f917fd9.svg#"+name); icon.append(use);
  return icon;
}

function mrMenu(area, title, test) {
  const menu = mrElement("div", area, "", "mr-chooser mr-actions-dropdown");
  if (test) menu.dataset.testid = test;
  const trigger = mrButton(menu, title, () => {
    list.hidden = !list.hidden;
    trigger.setAttribute("aria-expanded", String(!list.hidden));
  }, "mr-compact");
  trigger.dataset.testid = "base-dropdown-toggle";
  if (test === "mr-code-dropdown") trigger.append(mrIcon("chevron-down"));
  trigger.setAttribute("aria-expanded", "false");
  const list = mrElement("div", menu, "", "mr-popover");
  list.hidden = true;
  menu.addEventListener("focusout", e => {
    if (!menu.contains(e.relatedTarget)) {list.hidden = true; trigger.setAttribute("aria-expanded","false");}
  });
  menu.onkeydown = e => {
    if (e.key === "Escape") {list.hidden = true; trigger.setAttribute("aria-expanded","false"); trigger.focus();}
  };
  return list;
}

function mrSideField(side, title, test) {
  const group = mrElement("section", side, "", "mr-side-field");
  if (test) group.dataset.testid = test;
  mrElement("strong", group, title);
  return group;
}

async function mrTabData(endpoint, tab, pageParam="page") {
  // Counts use the API's total without loading complete patches or all commits.
  const url = new URL(endpoint, location.origin);
  url.searchParams.set("per_page", tab ? 20 : 1);
  const page = Number(params.get(pageParam));
  if (tab && Number.isSafeInteger(page) && page > 1) url.searchParams.set("page",page);
  const response = await requestApi(url);
  if (!response.ok) return null;
  return {items:tab ? await response.json() : [], total:response.headers.get("X-Total"), next:response.headers.get("X-Next-Page")};
}

async function mrDetailLayout(detail, mr, project) {
  const root = byId("review-view");
  root.classList.add("mr-page","mr-detail");
  root.dataset.uploadProject = project.id;
  const title = byId("review-title");
  title.textContent = mr.title;
  title.className = "mr-heading";
  title.dataset.testid = "title-content";
  title.setAttribute("role", "heading"); title.setAttribute("aria-level","1");
  const detailPath = reviewPath(mr.iid);
  const tab = pathParts[separator + 3] || "";
  const numbered = projectApi + "/merge_requests/" + mr.iid;
  const actions = mrActionArea(root);
  actions.classList.add("mr-detail-actions");
  const codeMenu = mrMenu(actions, reviewText("Code","Код"), "mr-code-dropdown");
  const raw = mrLink(codeMenu, reviewText("Plain diff","Обычный diff"), detailPath + ".diff");
  raw.dataset.testid = "download-plain-diff-menu-item";
  const patch = mrLink(codeMenu, reviewText("Patches","Патчи"), detailPath + ".patch");
  patch.dataset.testid = "download-email-patches-menu-item";
  if (mrCanEditPage(detail,mr,project)) {
    const edit=mrLink(actions,reviewText("Edit","Изменить текст запроса"),detailPath+"/edit","mr-button");
    edit.dataset.testid="edit-title-button";
  }
  byId("edit-review-text").hidden=true;
  const more = mrMenu(actions, "⋯");
  const draft = byId("toggle-review-draft");
  draft.textContent = mr.draft ? reviewText("Mark as ready","Готов к слиянию") : reviewText("Mark as draft","Пометить черновиком");
  more.append(draft);
  if (mrCanEditPage(detail,mr,project)) subscriptionButton(more,numbered,mr.subscribed,reviewText);
  const todo = byId("review-todo");
  todo.className="mr-icon-button"; todo.replaceChildren(mrIcon("todo-done"));
  todo.setAttribute("aria-label",reviewText("Add a to-do item","Добавить в список дел"));
  actions.insertBefore(todo,more.parentElement);
  const summary = mrElement("div", root, "", "mr-detail-summary");
  const state = mrElement("span", summary, "", "mr-state-"+mr.state);
  const {mountStatusBadge} = await loadGitLabUI("issuable");
  mountStatusBadge(state, {
    issuableType: "merge_request", state: mr.state, isDraft: mr.draft,
    archived: project.archived, imported: detail.imported_history,
  });
  mrElement("strong",summary,mr.author.name);
  summary.append(reviewText(" requested to merge "," хочет слить "));
  const sourceProject = mr.source_project_id === project.id ? project : await json("/api/v4/projects/"+mr.source_project_id).catch(()=>null);
  if (sourceProject) mrLink(summary,mr.source_branch,"/"+sourceProject.path_with_namespace+"/-/tree/"+encodeURIComponent(mr.source_branch), "mr-branch-chip");
  else mrElement("code",summary,mr.source_branch,"mr-branch-chip");
  const copy = mrButton(summary,"",() => run(async () => {
    await navigator.clipboard.writeText(mr.source_branch);
    copy.title=reviewText("Copied","Скопировано");
  }),"mr-icon-button"); copy.append(mrIcon("copy-to-clipboard",14));
  copy.title=reviewText("Copy branch name","Скопировать название ветки"); copy.setAttribute("aria-label",copy.title);
  summary.append(reviewText(" into "," в "));
  mrLink(summary,mr.target_branch,projectPath+"/-/tree/"+encodeURIComponent(mr.target_branch), "mr-branch-chip");
  const date = mrElement("time",summary,mrRelativeTime(mr.created_at));
  date.dateTime = mr.created_at; date.title = new Date(mr.created_at).toLocaleString();

  const tabs = mrElement("div",root,"","mr-tabs mr-detail-tabs");
  const diffVersion = tab === "diffs" ? params.get("diff_id") : null;
  const versionPath = numbered+"/versions";
  const [notes,commits,pipelines,diffs,versions,oldDiff] = await Promise.all([
    mrTabData(numbered+"/notes",false),
    mrTabData(numbered+"/commits",tab==="commits"),
    mr.sha ? mrTabData(numbered+"/pipelines",tab==="pipelines") : null,
    mrTabData(numbered+"/diffs",tab==="diffs" && !diffVersion),
    tab==="diffs" ? mrTabData(versionPath,true,"version_page") : null,
    diffVersion ? requestApi(versionPath+"/"+encodeURIComponent(diffVersion)).then(response=>response.ok ? response.json() : null) : null
  ]);
  const tabInfo = [
    ["",reviewText("Overview","Обзор"), notes?.total], ["commits",reviewText("Commits","Коммиты"), commits?.total],
    ["pipelines",reviewText("Pipelines","Конвейеры"), pipelines?.total], ["reports",reviewText("Reports","Отчёты"), null],
    ["diffs",reviewText("Changes","Изменения"),diffs?.total]
  ];
  for (const [key,label,count] of tabInfo) {
    const a = mrLink(tabs,label+" ",detailPath+(key ? "/"+key : ""));
    a.dataset.testid = (key || "notes") + "-tab";
    if (key === tab) a.setAttribute("aria-current","page");
    mrElement("span",a,count || "–","mr-counter");
  }
  const grid = mrElement("div",root,"","mr-detail-grid");
  const main = mrElement("div",grid,"","mr-main-column");
  const side = mrElement("aside",grid,"","mr-side-column");
  const sidebarToggle = mrButton(root,"",() => {
    const open=side.classList.toggle("mr-sidebar-open");
    sidebarToggle.setAttribute("aria-expanded",String(open));
    if (open) side.querySelector("button")?.focus();
  },"mr-sidebar-toggle");
  sidebarToggle.setAttribute("aria-label",reviewText("Expand sidebar","Развернуть боковую панель"));
  sidebarToggle.setAttribute("aria-expanded","false"); sidebarToggle.append(mrIcon("collapse-right"));
  title.after(sidebarToggle);
  const close = mrButton(side,reviewText("Close sidebar","Закрыть боковую панель"),() => {
    side.classList.remove("mr-sidebar-open"); sidebarToggle.setAttribute("aria-expanded","false"); sidebarToggle.focus();
  },"mr-sidebar-close");
  side.onkeydown=e=>{if (e.key==="Escape") close.click();};
  const editable=effectiveLevel(project)>=30 && !detail.imported_history && !project.archived && !project.marked_for_deletion_on;
  const me=editable ? await json("/api/v4/user") : null;
  const put = changes => run(async()=>{await sendJson(numbered,changes,"PUT");location.reload();});
  function allowSelf(group, users, callback) {
    const line=mrElement("p",group,users.map(u=>u.name).join(", ") || reviewText("None","Нет"));
    if (editable && !users.length) {
      line.append(" - ");
      mrButton(line,reviewText("assign yourself","назначить себя"),callback,"mr-inline-link");
    }
  }
  const assigned = mrSideField(side,(mr.assignees.length || "0")+" "+reviewText(mr.assignees.length === 1 ? "Assignee" : "Assignees","Исполнители"),"assignee-block-container");
  allowSelf(assigned,mr.assignees,()=>put({assignee_id:me.id}));
  const reviewer=mrSideField(side,reviewText("Reviewer","Рецензент"),"reviewer-block-container");
  const reviewers=mr.reviewers || [];
  allowSelf(reviewer,reviewers,()=>put({reviewer_ids:[me.id]}));
  if (editable) {
    let reviewerField;
    const button=mrButton(reviewer,reviewText("Edit","Изменить"),()=>run(async()=>{
      if (reviewerField) {reviewerField.hidden=!reviewerField.hidden;return;}
      button.disabled=true;
      try {
        const members=await mrAll(projectApi+"/members/all");
        reviewerField=mrElement("div",reviewer,"","mr-sidebar-editor");
        mrChooser(reviewerField,{
          options:()=>[{label:reviewText("None","Нет"),value:0},...members.map(u=>({label:u.name,value:u.id}))],
          selected:v=>v===(reviewers[0]?.id || 0),
          choose:v=>put({reviewer_ids:v ? [v] : []}),
          caption:()=>reviewers[0]?.name || reviewText("Select reviewer","Выбрать рецензента")
        });
        reviewerField.querySelector("button").click();
      } finally {button.disabled=false;}
    }),"mr-side-edit");
    button.setAttribute("aria-label",reviewText("Change reviewer","Изменить рецензента"));
  }
  const labelGroup = mrSideField(side,reviewText("Labels","Метки"),"sidebar-labels");
  if (mr.labels.length) {
    for (const name of mr.labels) {
      const label = mrLink(labelGroup,name,reviewPath()+"?"+new URLSearchParams({labels:name}),"mr-label");
      label.dataset.testid = "selected-label-content"; label.dataset.qaLabelName = name;
    }
  } else mrElement("p",labelGroup,reviewText("None","Нет"));
  const milestone = mrSideField(side,reviewText("Milestone","Этап"),"sidebar-milestones");
  if (mr.milestone) mrLink(milestone,mr.milestone.title,projectPath+"?milestone="+mr.milestone.id).dataset.testid="milestone-link";
  else mrElement("p",milestone,reviewText("None","Нет"));
  const metadata = byId("review-milestone-edit");
  if (!metadata.hidden) {
    const section = mrElement("details",side,"","mr-side-attributes");
    mrElement("summary",section,reviewText("Edit attributes","Изменить атрибуты")); section.append(metadata);
    for (const [group,field,label] of [
      [assigned,"assignee_id",reviewText("Change assignee","Изменить исполнителя")],
      [labelGroup,"labels",reviewText("Edit labels","Изменить метки")],
      [milestone,"milestone_id",reviewText("Edit milestone","Изменить этап")]
    ]) {
      const edit=mrButton(group,reviewText("Edit","Изменить"),()=>{section.open=true;metadata.elements[field].focus();},"mr-side-edit");
      edit.setAttribute("aria-label",label);
    }
  }
  const workItems = mrSideField(side,reviewText("Work items","Рабочие элементы"));
  const closing = await json(numbered+"/closes_issues").catch(()=>null);
  if (closing && closing.length) {
    for (const issue of closing) mrLink(workItems,"#"+issue.iid+" "+issue.title,issue.web_url);
  } else if (closing) mrElement("p",workItems,reviewText("None","Нет"));
  else workItems.hidden = true;
  const participants=await mrAll(numbered+"/participants");
  const participantsBox=mrSideField(side,participants.length+" "+reviewText(participants.length===1 ? "Participant" : "Participants","Участники"));
  for (const user of participants) {
    const link=mrLink(participantsBox,"",user.web_url,"mr-participant");
    const img=mrElement("img",link);img.alt=user.name;img.title=user.name;img.width=24;img.height=24;img.src=user.avatar_url;
  }
  byId("review-milestone").hidden = true;
  byId("review-status").hidden = true;
  const overview = mrElement("div",main);
  const description = byId("review-description");
  description.dataset.testid = "description-content";
  description.classList.add("mr-prose");
  if (mr.description) await workProse(description,mr.description);
  overview.append(description);
  await mrReactions(overview,numbered+"/award_emoji",Boolean(project.archived || project.marked_for_deletion_on));
  const approvals=byId("review-approvals");
  const vote=byId("vote-approval");
  approvals.prepend(mrIcon("users"),vote);
  overview.append(approvals);
  const widget = mrElement("section",overview,"","mr-widget");
  widget.dataset.testid = "mr-widget-content";
  const merge = byId("merge-review");
  merge.dataset.testid = "merge-button";
  merge.textContent = reviewText("Merge","Слить изменения");
  const statusText = {opened:reviewText("Open","Открыт"),closed:reviewText("Closed","Закрыт"),merged:reviewText("Merged","Слит")};
  const reason = {
    mergeable:reviewText("Ready to merge!","Можно выполнить слияние"),
    conflict:reviewText("Merge conflicts must be resolved.","Перед слиянием разрешите конфликты."),
    draft_status:reviewText("Merge request must not be draft.","Запрос пока в черновиках."),
    discussions_not_resolved:reviewText("All threads must be resolved.","Перед слиянием завершите все обсуждения."),
    not_open:statusText[mr.state]
  };
  const widgetHead=mrElement("div",widget,"","mr-widget-heading");
  const mark=mrElement("span",widgetHead,"","mr-widget-indicator");
  mark.append(mrIcon("check",12));
  if (mr.detailed_merge_status !== "mergeable" && mr.state !== "merged") mark.hidden=true;
  mrElement("strong",widgetHead,reason[mr.detailed_merge_status] || statusText[mr.state]);
  const mergeOptions=mrElement("div",widget,"","mr-merge-options");
  const collapse=mrButton(widgetHead,"",()=>{
    mergeOptions.hidden=!mergeOptions.hidden; collapse.setAttribute("aria-expanded",String(!mergeOptions.hidden));
  },"mr-icon-button");
  collapse.title=reviewText("Toggle merge options","Параметры слияния"); collapse.setAttribute("aria-label",collapse.title);
  collapse.setAttribute("aria-expanded","true"); collapse.append(mrIcon("chevron-down"));
  const strategy=byId("merge-strategy");
  if (!merge.hidden) {
    const immediate=mrElement("div",mergeOptions,"","mr-visible-options");
    const remove=byId("remove-merge-source"), removeLabel=remove.closest("label");
    for (const text of [...removeLabel.childNodes].filter(n=>n.nodeType===Node.TEXT_NODE)) text.remove();
    removeLabel.append(" "+reviewText("Delete source branch","Удалить исходную ветку после слияния"));
    immediate.append(removeLabel);
    const squashLabel=mrElement("label",immediate);
    const squash=mrElement("input",squashLabel); squash.type="checkbox";
    squash.checked=strategy.value==="squash"; squash.disabled=project.squash_option==="never" || project.squash_option==="always";
    squashLabel.append(" "+reviewText("Squash commits","Объединить коммиты"));
    squash.onchange=()=>{strategy.value=squash.checked?"squash":(["merge","rebase_merge"].includes(project.merge_method)?"merge_commit":"fast_forward");strategy.dispatchEvent(new Event("change"));};
    strategy.addEventListener("change",()=>{squash.checked=strategy.value==="squash";});
    if (commits?.total && Number(commits.total)>0) {
      const count=Number(commits.total);
      const expected=["merge","rebase_merge"].includes(project.merge_method) ? reviewText(" and 1 merge commit"," и 1 коммит слияния") : "";
      mrElement("small",mergeOptions,reviewText("• "+count+(count===1?" commit":" commits")+expected+" will be added to "+mr.target_branch+".","• Коммитов для "+mr.target_branch+": "+count+expected+"."));
    }
    mergeOptions.append(merge);
  }
  const settings = mrElement("details",mergeOptions,"","mr-advanced-options");
  mrElement("summary",settings,reviewText("Merge options","Дополнительные параметры слияния"));
  settings.append(byId("strategy-box"),byId("check-merge"));
  mergeOptions.append(byId("merge-check-status").parentElement);
  if (detail.source_removed !== null && detail.source_removed !== undefined) {
    mrElement("p",widget,detail.source_removed
      ? reviewText("The source branch was deleted.","Исходная ветка удалена при слиянии.")
      : reviewText("The source branch was kept.","Правила проекта сохранили исходную ветку."));
  }
  if (detail.merge_sha) {
    const receipt = mrElement("p",widget,reviewText("Merged at ","Слит в "));
    mrLink(receipt,detail.merge_sha.slice(0,8),projectPath+"/-/commit/"+detail.merge_sha);
  }

  const activityBar=mrElement("div",overview,"","mr-activity-bar");
  const activity = mrElement("h2",activityBar,reviewText("Activity","Активность"),"mr-activity-heading");
  const controls=mrElement("div",activityBar,"","mr-activity-controls");
  const activityFilter=mrElement("select",controls);
  activityFilter.setAttribute("aria-label",reviewText("Activity filter","Фильтр активности"));
  activityFilter.add(new Option(reviewText("All activity","Вся активность"),"all"));
  activityFilter.add(new Option(reviewText("Comments only","Только комментарии"),"comments"));
  const sort=mrButton(controls,"",()=>{
    const list=byId("comments"); list.classList.toggle("mr-newest-first");
    sort.setAttribute("aria-pressed",String(list.classList.contains("mr-newest-first")));
  },"mr-icon-button");
  sort.setAttribute("aria-label",reviewText("Reverse activity sort order","Изменить порядок активности")); sort.append(mrIcon("sort-lowest"));
  activityFilter.onchange=()=>{
    byId("comments").classList.toggle("mr-comments-only",activityFilter.value==="comments");
  };
  overview.append(byId("older-comments"),byId("comments"));
  const empty = byId("comments").querySelector("li:only-child");
  if (empty && !empty.dataset.testid) {
    empty.textContent = reviewText("No activity to display","Пока нет активности");
    empty.className="mr-empty-activity";
    const illustration = document.createElement("img");
    illustration.src = "/assets/reviews/empty-activity-md.svg";
    illustration.alt = ""; illustration.width = 144; illustration.height = 144;
    empty.prepend(illustration);
  }
  const commentForm = byId("comment-form");
  const commentLabel=commentForm.elements.body.closest("label");
  for (const text of [...commentLabel.childNodes].filter(n=>n.nodeType===Node.TEXT_NODE)) text.remove();
  commentForm.elements.body.setAttribute("aria-label",reviewText("Comment","Комментарий"));
  commentForm.elements.body.dataset.testid = "comment-field";
  const submitComment = commentForm.querySelector("button");
  submitComment.textContent = reviewText("Comment","Отправить");
  mountProjectMarkdownEditor(commentForm.elements.body, reviewText("Comment","Комментарий"));
  const actionsBar = mrElement("div",commentForm,"","mr-comment-actions");
  actionsBar.dataset.testid = "comment-button";
  actionsBar.append(submitComment);
  const type = mrElement("select", actionsBar);
  type.name="comment_type";
  type.setAttribute("aria-label",reviewText("Comment type","Тип комментария"));
  type.add(new Option(reviewText("Comment","Комментарий"),"note"));
  type.add(new Option(reviewText("Start thread","Начать обсуждение"),"thread"));
  type.onchange = () => {
    submitComment.textContent = type.value==="thread" ? reviewText("Start thread","Начать обсуждение") : reviewText("Comment","Отправить");
  };
  overview.append(commentForm,byId("edit-review"));
  overview.hidden = Boolean(tab);
  if (tab) {
    const area = mrElement("div",main,"","mr-tab-content");
    const data = {commits,pipelines,diffs:diffVersion ? (oldDiff && {items:oldDiff.diffs}) : diffs}[tab];
    if (tab === "reports") {
      mrElement("h2",area,reviewText("Merge request reports","Отчёты запроса на слияние"));
      area.append(widget);
    } else if (!data) {
      mrElement("p",area,reviewText("This information is unavailable.","Эти сведения недоступны."));
    } else if (tab === "diffs") {
      if (versions?.items.length) {
        const label = mrElement("label",area,reviewText("Compare version","Версия изменений"));
        const selector = mrElement("select",label);
        selector.add(new Option(reviewText("Latest changes","Последние изменения"),""));
        const items = oldDiff && !versions.items.some(version=>version.id===oldDiff.id)
          ? [...versions.items,oldDiff] : versions.items;
        for (const version of items) {
          selector.add(new Option(version.head_commit_sha.slice(0,8)+" · "+new Date(version.created_at).toLocaleString(),version.id));
        }
        selector.value=diffVersion || "";
        selector.onchange=()=>{
          const query = new URLSearchParams(location.search);
          query.delete("page");
          if (selector.value) query.set("diff_id",selector.value);
          else query.delete("diff_id");
          location.href=detailPath+"/diffs?"+query;
        };
        if (versions.next) {
          const query = new URLSearchParams(location.search);
          query.set("version_page",versions.next);
          mrLink(area,reviewText("Older versions","Предыдущие версии"),"?"+query,"mr-button");
        }
        if (Number(params.get("version_page"))>1) {
          const query = new URLSearchParams(location.search);
          query.set("version_page",Number(params.get("version_page"))-1);
          mrLink(area,reviewText("Newer versions","Следующие версии"),"?"+query,"mr-button");
        }
      }
      for (const file of data.items) {
        const section = mrElement("details",area,"","mr-diff-file"); section.open=true;
        mrElement("summary",section,file.new_path);
        mrElement("pre",section,file.diff,"mr-patch");
      }
      if (!diffVersion) area.append(byId("start-line-note"),byId("line-note-form"));
    } else {
      const list = mrElement("ul",area,"","mr-results");
      for (const item of data.items) {
        const row = mrElement("li",list);
        mrLink(row,tab === "commits" ? item.title : "#"+item.iid+" · "+item.status,item.web_url);
        mrElement("small",row,tab === "commits" ? item.short_id+" · "+item.author_name : item.ref);
      }
      if (!list.children.length) mrElement("p",area,tab === "commits" ? reviewText("There are no commits yet.","Пока нет коммитов.") : reviewText("No pipelines to show","Пока нет конвейеров."));
    }
    if (data?.next) mrLink(area,reviewText("Next","Далее"),"?page="+encodeURIComponent(data.next),"mr-button");
    if (Number(params.get("page")) > 1) mrLink(area,reviewText("Previous","Назад"),"?page="+(Number(params.get("page"))-1),"mr-button");
  }
  byId("patch").hidden = true;
  if (tab !== "diffs" || diffVersion) { byId("start-line-note").hidden = true; byId("line-note-form").hidden = true; }
  root.querySelectorAll(":scope > h2").forEach(h=>{if (h!==title) h.hidden=true;});
  activity.id="mr-activity-heading";
  if (tab) {side.hidden = true; sidebarToggle.hidden=true;}
}

async function mrReactions(container, endpoint, readOnly) {
  const area = mrElement("div",container,"","mr-reactions");
  const [catalog, currentUser] = await Promise.all([json("/assets/reviews/emoji.json"),json("/api/v4/user")]);
  let items = await mrAll(endpoint);
  let busy = false;
  async function toggle(name) {
    if (busy || readOnly) return;
    busy = true;
    try {
      const mine = items.find(r=>r.name===name && r.user.id===currentUser.id);
      if (mine) {
        const response = await requestApi(endpoint+"/"+mine.id,{method:"DELETE"});
        if (!response.ok) throw new Error("HTTP "+response.status);
      } else await sendJson(endpoint,{name});
      items = await mrAll(endpoint);
      render();
      area.querySelector('[data-reaction="'+CSS.escape(name)+'"]')?.focus();
    } finally {busy=false;}
  }
  function render() {
    area.replaceChildren();
    const names = new Set(["thumbsup","thumbsdown",...items.map(r=>r.name)]);
    for (const name of names) {
      const matches = items.filter(r=>r.name===name);
      const btn = mrButton(area,(catalog.glyphs[name] || name)+" "+matches.length,()=>run(()=>toggle(name)));
      btn.dataset.reaction = name;
      btn.dataset.testid = "award-button";
      btn.title = name+" · "+matches.map(r=>r.user.name).join(", ");
      btn.setAttribute("aria-label",name+" ("+matches.length+")");
      btn.setAttribute("aria-pressed",String(matches.some(r=>r.user.id===currentUser.id)));
      btn.disabled = readOnly;
    }
    if (readOnly) return;
    const picker = mrElement("div",area,"","mr-chooser");
    const trigger = mrButton(picker,"☺",()=>{
      dialog.hidden = !dialog.hidden;
      trigger.setAttribute("aria-expanded",String(!dialog.hidden));
      if (!dialog.hidden) {search.value="";showOptions();search.focus();}
    });
    trigger.dataset.testid = "add-reaction-button";
    trigger.setAttribute("aria-label",reviewText("Add reaction","Добавить реакцию"));
    trigger.setAttribute("aria-expanded","false");
    const dialog = mrElement("div",picker,"","mr-popover mr-emoji-popover");
    dialog.hidden = true;
    const search = mrElement("input",dialog);
    search.type = "search"; search.placeholder = reviewText("Search emoji","Поиск эмодзи");
    search.setAttribute("aria-label",search.placeholder);
    const results = mrElement("div",dialog,"","mr-emoji-grid");
    function showOptions() {
      results.replaceChildren();
      const term = search.value.toLowerCase().trim();
      const aliases = new Set(Object.entries(catalog.aliases).filter(([name])=>term && name.includes(term)).map(([,value])=>value));
      for (const [name,glyph] of Object.entries(catalog.glyphs).filter(([n,g])=>!term || n.includes(term) || g===term || aliases.has(n)).slice(0,80)) {
        const btn = mrButton(results,glyph,()=>run(()=>toggle(name))); btn.title=name; btn.setAttribute("aria-label",name);
      }
    }
    search.oninput = showOptions;
    picker.onkeydown = e=>{
      if(e.key==="Escape"){dialog.hidden=true;trigger.setAttribute("aria-expanded","false");trigger.focus();}
    };
    picker.addEventListener("focusout",e=>{
      if(!picker.contains(e.relatedTarget)){dialog.hidden=true;trigger.setAttribute("aria-expanded","false");}
    });
  }
  render();
}
