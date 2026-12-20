"use strict";

// The surrounding application is loaded before page initialization.
function wi(en, ru) {
  return /^ru\b/i.test(document.documentElement.lang) ? ru : en;
}

function workPath(item = "") {
  return projectPath + "/-/work_items" + (item ? "/" + encodeURIComponent(item) : "");
}

function workText(section) {
  for (const element of section.querySelectorAll("[data-work-en]")) {
    if (!/^ru\b/i.test(document.documentElement.lang)) element.textContent = element.dataset.workEn;
  }
}

function workTime(value) {
  const then = Date.parse(value);
  const elapsed = (then - Date.now()) / 1000;
  const format = new Intl.RelativeTimeFormat(document.documentElement.lang, {numeric:"auto"});
  for (const [unit, length] of [["year",31536000], ["month",2592000], ["day",86400], ["hour",3600], ["minute",60]]) {
    if (Math.abs(elapsed) >= length) return format.format(Math.trunc(elapsed / length), unit);
  }
  return wi("just now","только что");
}

function workUploadUrl(path, element) {
  const id = element.closest("[data-upload-project]")?.dataset.uploadProject;
  return (/^\d+$/.test(id) ? "/-/project/"+id : projectPath) + path;
}

async function workProse(element, text) {
  const fragment=document.createDocumentFragment();
  await renderProjectMarkdown(fragment,text || "",new URL(projectPath+"/",location.origin));
  for (const [selector,attribute] of [["a[href]","href"],["img[src]","src"]]) {
    for (const item of fragment.querySelectorAll(selector)) {
      const target=new URL(item.getAttribute(attribute),location.origin);
      if (target.origin===location.origin && /^\/uploads\/[a-f0-9]{32}\/[^/]+$/.test(target.pathname)) {
        item.setAttribute(attribute,workUploadUrl(target.pathname,element));
        if (item.localName==="img") item.loading="lazy";
      }
    }
  }
  element.replaceChildren(fragment);
}

function workAttachments(form, input, frame, tools) {
  const chooser = document.createElement("input");
  chooser.type = "file"; chooser.multiple = true;
  chooser.dataset.testid = "file-upload-field";
  chooser.className = "work-upload-input";
  chooser.setAttribute("aria-label",wi("Attach a file or image","Прикрепить файл или изображение"));
  if (form.classList.contains("new-note")) chooser.classList.add("dz-hidden-input");
  const trigger = node("button","",tools);
  const icon = document.createElementNS("http://www.w3.org/2000/svg","svg");
  icon.setAttribute("width","16"); icon.setAttribute("height","16"); icon.setAttribute("aria-hidden","true");
  const use = document.createElementNS(icon.namespaceURI,"use");
  use.setAttribute("href","/assets/icons-c33971e20f30a791de3ca935bad7098d65eac64b537ff98fed28c2589f917fd9.svg#paperclip"); icon.append(use); trigger.append(icon);
  trigger.type = "button";
  trigger.dataset.testid = "attachment";
  trigger.title = wi("Attach a file or image","Прикрепить файл или изображение");
  trigger.setAttribute("aria-label",trigger.title);
  trigger.onclick = () => chooser.click();
  tools.append(chooser);
  const status = node("span","",frame);
  status.className = "work-upload-status"; status.setAttribute("role","status");
  const visibility = form.elements.internal;
  const internal = () => visibility?.checked || form.dataset.internalNote === "true";
  const updateAttachment = () => {
    trigger.hidden = Boolean(internal() && !form.dataset.internalUpload);
    chooser.disabled = trigger.disabled = trigger.hidden || Boolean(form.dataset.uploading);
  };
  visibility?.addEventListener("change", () => {
    updateAttachment();
    status.textContent = "";
  });
  async function attach(files) {
    if (!files.length || form.dataset.uploading || form.dataset.submitting || input.readOnly) return;
    if (internal() && !form.dataset.internalUpload) {
      status.textContent = wi("Project uploads are unavailable for internal notes.","Загрузки проекта недоступны для внутренних заметок.");
      return;
    }
    const submit = form.querySelector("[type=submit],.work-primary");
    form.dataset.uploading = "true";
    const visibilityDisabled = visibility?.disabled;
    if (visibility) visibility.disabled = true;
    updateAttachment();
    if (submit) submit.disabled = true;
    try {
      for (const file of files) {
        status.textContent = wi("Uploading ","Загрузка ")+file.name+"…";
        const data = new FormData(); data.append("file",file,file.name);
        const id = frame.closest("[data-upload-project]")?.dataset.uploadProject;
        const api = /^\d+$/.test(id) ? "/api/v4/projects/"+id : projectApi;
        const path = internal() ? form.dataset.internalUpload : api+"/uploads";
        const result = await json(path,{method:"POST",body:data});
        const start = input.selectionStart, end = input.selectionEnd;
        const preceding = start && !/\s$/.test(input.value.slice(0,start)) ? " " : "";
        input.setRangeText(preceding+result.markdown,start,end,"end");
        input.dispatchEvent(new Event("input",{bubbles:true}));
      }
    } finally {
      delete form.dataset.uploading;
      chooser.value = "";
      status.textContent = "";
      if (visibility) visibility.disabled = visibilityDisabled;
      updateAttachment();
      if (submit) submit.disabled = !form.checkValidity();
      input.focus();
    }
  }
  chooser.onchange = () => run(() => attach(Array.from(chooser.files)));
  frame.addEventListener("dragover",event => {
    if (Array.from(event.dataTransfer.types).includes("Files")) event.preventDefault();
  });
  frame.addEventListener("drop",event => {
    if (!event.dataTransfer.files.length) return;
    event.preventDefault();
    run(() => attach(Array.from(event.dataTransfer.files)));
  });
  input.addEventListener("paste",event => {
    if (!event.clipboardData.files.length) return;
    event.preventDefault();
    run(() => attach(Array.from(event.clipboardData.files)));
  });
  form.addEventListener("submit",event => {
    if (form.dataset.uploading) { event.preventDefault(); event.stopImmediatePropagation(); }
  },true);
}

let projectEditorSequence = 0;

function mountProjectMarkdownEditor(input, labelText) {
  const form=input.form;
  const label=input.closest("label");
  if (!input.id) input.id="project-editor-"+ ++projectEditorSequence;
  input.setAttribute("aria-label",labelText);
  const frame=document.createElement("div");
  frame.className="work-editor";
  if (label) {
    label.htmlFor=input.id;
    label.after(frame);
  } else input.before(frame);
  const tools=node("div","",frame);
  tools.className="work-editor-tools";
  tools.setAttribute("role","toolbar");
  frame.append(input);
  const toggle=node("button",wi("Preview","Предпросмотр"),frame);
  toggle.className="work-editor-preview";
  toggle.type="button";
  const preview=node("div","",frame);
  preview.className="work-preview";
  preview.hidden=true;
  workEditor(form,input);
  return frame;
}

function workEditor(form, input = form.elements.description) {
  if (input.hasAttribute("data-work-markdown-field")) input.dataset.testid = "markdown-editor-form-field";
  const frame = input.closest(".work-editor");
  const tools = frame.querySelector(".work-editor-tools");
  const preview = frame.querySelector(".work-preview");
  const toggle = frame.querySelector(".work-editor-preview");
  if (tools.children.length) return;
  input.placeholder ||= wi("Write a comment…","Напишите текст…");
  tools.dataset.testid = "formatting-toolbar";
  tools.setAttribute("aria-label",wi("Editor toolbar","Панель редактора"));
  const modifier = /Mac|iPhone|iPad/.test(navigator.platform) ? "⌘" : "Ctrl+";
  function change(text, start, end, selectStart, selectEnd) {
    if (input.readOnly || input.disabled || (input.maxLength >= 0 && input.value.length+text.length-(end-start)>input.maxLength)) return;
    input.setRangeText(text,start,end,"end");
    input.setSelectionRange(selectStart,selectEnd);
    input.dispatchEvent(new Event("input",{bubbles:true}));
    input.focus();
  }
  function wrap(left, right) {
    let start=input.selectionStart, end=input.selectionEnd;
    const selected=input.value.slice(start,end);
    if (left && right && start>=left.length && input.value.slice(start-left.length,start)===left && input.value.slice(end,end+right.length)===right) {
      start-=left.length;
      end+=right.length;
      change(selected,start,end,start,start+selected.length);
    } else {
      change(left+selected+right,start,end,start+left.length,start+left.length+selected.length);
    }
  }
  function lines(prefix) {
    const start=input.value.slice(0,input.selectionStart).lastIndexOf("\n")+1;
    const next=input.value.indexOf("\n",Math.max(input.selectionEnd-1,input.selectionStart));
    const end=next<0 ? input.value.length : next;
    const originals=input.value.slice(start,end).split("\n");
    const allPrefixed=originals.every((line,index)=>line.startsWith(prefix(index)));
    const changed=originals.map((line,index)=>allPrefixed ? line.slice(prefix(index).length) : prefix(index)+line).join("\n");
    change(changed,start,end,start,start+changed.length);
  }
  function link() {
    const start=input.selectionStart, end=input.selectionEnd;
    const label=input.value.slice(start,end);
    const target="https://";
    const content="["+label+"]("+target+")";
    const urlStart=start+label.length+3;
    change(content,start,end,urlStart,urlStart+target.length);
  }
  function action(parent, id, icon, title, handler) {
    const button=node("button","",parent);
    button.type="button";
    button.dataset.testid=id;
    button.title=title;
    button.setAttribute("aria-label",title);
    button.append(repoIcon(icon));
    button.onclick=handler;
    return button;
  }
  const skip=node("button",wi("Skip to input","Перейти к полю ввода"),tools);
  skip.type="button"; skip.dataset.testid="skip-to-input"; skip.className="work-skip-editor";
  skip.onclick=()=>input.focus();
  const styleMenu=node("div","",tools);
  styleMenu.className="work-style-picker";
  const normal=wi("Normal text","Обычный текст");
  const styleButton=action(styleMenu,"text-styles","title",wi("Text style ","Стиль текста ")+normal,()=>{
    styles.hidden=!styles.hidden;
    styleButton.setAttribute("aria-expanded",String(!styles.hidden));
    if (!styles.hidden) styles.querySelector("button").focus();
  });
  styleButton.setAttribute("aria-expanded","false");
  styleButton.setAttribute("aria-haspopup","menu");
  const styles=node("div","",styleMenu);
  styles.hidden=true; styles.className="work-style-options"; styles.setAttribute("role","menu");
  const closeStyles=()=>{
    styles.hidden=true;
    styleButton.setAttribute("aria-expanded","false");
  };
  for (let level=0;level<=6;level++) {
    const label=level ? wi("Heading ","Заголовок ")+level : normal;
    const choose=node("button",label,styles);
    choose.type="button"; choose.setAttribute("role","menuitem");
    choose.onclick=()=>{
      closeStyles();
      const start=input.value.slice(0,input.selectionStart).lastIndexOf("\n")+1;
      const newline=input.value.indexOf("\n",input.selectionStart);
      const end=newline<0 ? input.value.length : newline;
      const text=input.value.slice(start,end).replace(/^#{1,6}\s+/,"");
      const prefix=level ? "#".repeat(level)+" " : "";
      change(prefix+text,start,end,start+prefix.length,start+prefix.length+text.length);
    };
  }
  const updateStyle = () => {
    const lineStart=input.value.slice(0,input.selectionStart).lastIndexOf("\n")+1;
    const heading=/^(#{1,6})\s/.exec(input.value.slice(lineStart));
    const name=heading ? wi("Heading ","Заголовок ")+heading[1].length : normal;
    styleButton.setAttribute("aria-label",wi("Text style ","Стиль текста ")+name);
  };
  for (const event of ["input","keyup","click","select"]) input.addEventListener(event,updateStyle);
  styleMenu.onkeydown=e=>{
    if (e.key==="Escape") {closeStyles();styleButton.focus();}
  };
  styleMenu.addEventListener("focusout",e=>{if (!styleMenu.contains(e.relatedTarget)) closeStyles();});
  const definitions=[
    ["bold","bold",wi("Bold","Полужирный")+" ("+modifier+"B)",()=>wrap("**","**"),"b"],
    ["italic","italic",wi("Italic","Курсив")+" ("+modifier+"I)",()=>wrap("_","_"),"i"],
    ["strike","strikethrough",wi("Strikethrough","Зачёркнутый")+" ("+modifier+"Shift+X)",()=>wrap("~~","~~"),"shift+x"],
    ["blockquote","quote",wi("Insert a quote","Вставить цитату"),()=>lines(()=>"> ")],
    ["code","code",wi("Code","Код"),()=>{
      if (input.value.slice(input.selectionStart,input.selectionEnd).includes("\n")) wrap("```\n","\n```");
      else wrap("`","`");
    }],
    ["link","link",wi("Insert link","Вставить ссылку")+" ("+modifier+"K)",link,"k"],
    ["bullet-list","list-bulleted",wi("Add a bullet list","Добавить маркированный список"),()=>lines(()=>"- ")],
    ["ordered-list","list-numbered",wi("Add a numbered list","Добавить нумерованный список"),()=>lines(i=>(i+1)+". ")],
    ["task-list","list-task",wi("Add a checklist","Добавить список задач"),()=>lines(()=>"- [ ] ")],
    ["table","table",wi("Insert table","Вставить таблицу"),()=>{
      const text="| Header | Header |\n| ------ | ------ |\n|        |        |\n";
      const start=input.selectionStart;
      const lead=start && input.value[start-1]!=="\n" ? "\n" : "";
      change(lead+text,start,input.selectionEnd,start+lead.length+2,start+lead.length+8);
    }],
  ];
  for (const [id,icon,label,handler] of definitions) action(tools,id,icon,label,handler);
  input.addEventListener("keydown",e=>{
    if (e.altKey || !(e.ctrlKey || e.metaKey)) return;
    const key=(e.shiftKey ? "shift+" : "")+e.key.toLowerCase();
    const shortcut=definitions.find(([, , , , k])=>k===key);
    if (shortcut) {e.preventDefault();shortcut[3]();}
  });
  workAttachments(form,input,frame,tools);
  toggle.onclick=()=>run(async()=>{
    const entering=preview.hidden;
    if (entering) await workProse(preview,input.value);
    preview.hidden=!entering;
    input.hidden=tools.hidden=entering;
    toggle.textContent=entering ? wi("Continue editing","Продолжить редактирование") : wi("Preview","Предпросмотр");
    if (!entering) input.focus();
  });
}

async function workTemplates(form) {
  const input = form.elements.description;
  const index = projectApi + "/templates/issues";
  const choices = [];
  let page = "1";
  do {
    const response = await requestApi(index+"?per_page=100&page="+page,{cache:"no-store"});
    if (!response.ok) throw new Error("HTTP "+response.status);
    choices.push(...await response.json());
    page = response.headers.get("X-Next-Page");
  } while (page);
  if (!choices.length) return;
  const picker = document.createElement("details");
  picker.className = "work-templates";
  picker.dataset.testid = "template-dropdown";
  const summary = node("summary",wi("Choose a template","Выбрать шаблон"),picker);
  const options = node("div","",picker);
  let selected = null, loading = false;
  async function apply(template, force = false) {
    if (loading) return;
    if (!force && input.value && !window.confirm(wi("Replace the description with the template?","Заменить описание шаблоном?"))) return;
    const submit = form.querySelector("button[type=submit]");
    loading = true;
    submit.disabled = true;
    input.readOnly = true;
    try {
      const item = template ? await json(index+"/"+encodeURIComponent(template.key)) : {content:""};
      input.value = item.content;
      input.dispatchEvent(new Event("input",{bubbles:true}));
      summary.textContent = template?.name || wi("Choose a template","Выбрать шаблон");
      selected = template;
      picker.open = false;
    } finally {
      input.readOnly = false;
      loading = false;
      submit.disabled = false;
      input.focus();
    }
  }
  for (const template of choices) {
    const button = node("button",template.name,options);
    button.type = "button";
    button.dataset.testid = "template-item";
    button.onclick = () => run(() => apply(template));
  }
  for (const [label,action] of [[wi("No template","Без шаблона"),()=>apply(null)],[wi("Reset template","Сбросить шаблон"),()=>selected && apply(selected)]]) {
    const button = node("button",label,options);
    button.type = "button"; button.onclick = () => run(action);
  }
  form.querySelector(".work-description-label").after(picker);
  const wanted = params.get("issuable_template") || "default";
  const initial = choices.find(t=>t.name.toLowerCase()===wanted.toLowerCase());
  if (initial && !input.value) await apply(initial,true);
}

function configureWorkAttributes(form, issue) {
  for (const [name,title,none] of [
    ["assignee_id",wi("Assignee","Исполнитель"),wi("None","Не назначен")],
    ["labels",wi("Labels","Метки"),wi("None","Нет")],
    ["milestone_id",wi("Milestone","Этап"),wi("None","Без этапа")],
    ["due_date",wi("Dates","Даты"),wi("None","Нет")],
  ]) {
    const control = form.elements[name];
    const label = control.closest("label");
    const widget = document.createElement("div");
    widget.className = "work-widget";
    label.before(widget);
    const row = node("div","",widget);
    row.className = "work-heading";
    node("strong",title,row);
    const value = node("span","",widget);
    const refresh = () => {
      const selected = control.selectedOptions?.[0];
      value.textContent = selected && selected.value !== "0" ? selected.textContent : selected ? none : control.value || none;
    };
    if (!control.disabled) {
      const edit = node("button",wi("Edit","Изменить"),row);
      edit.type = "button";
      edit.dataset.testid = "edit-button";
      edit.onclick = () => {
        label.hidden = !label.hidden;
        value.hidden = !label.hidden;
        edit.setAttribute("aria-expanded",String(!label.hidden));
        if (!label.hidden) control.focus();
      };
      control.oninput = refresh;
    }
    widget.append(label);
    label.hidden = true;
    if (name === "due_date") control.value = issue?.due_date || "";
    refresh();
  }
}

async function initWorkForm(form, project, issue, titleOnly = false) {
  form.dataset.uploadProject = project.id;
  workText(form);
  if (issue) form.elements.title.value = issue.title;
  if (issue) {
    const type = form.elements.issue_type;
    if (issue.issue_type === "task" && !type.querySelector('[value="task"]')) {
      type.add(new Option(wi("Task","Подзадача"),"task"));
    }
    type.value = issue.issue_type || "issue";
    type.disabled = issue.issue_type === "task";
  }
  if (titleOnly) {
    for (const section of form.querySelectorAll(".work-fields > :not(:first-child), .work-attributes")) {
      if (!section.classList.contains("work-type")) section.hidden = true;
    }
  } else {
    const writable = effectiveLevel(project) >= 30;
    if (writable && (!issue || issue.user_permissions.can_set_issue_metadata)) await metadataForm(form,issue);
    if (issue) {
      form.elements.description.value = issue.description || "";
      form.elements.confidential.checked = issue.confidential;
    }
    if (wi("en","ru") === "en") {
      for (const [name,label] of [["assignee_id","Assignee"],["milestone_id","Milestone"],["description","Description"]])
        form.elements[name].setAttribute("aria-label",label);
      form.elements.assignee_id.options[0].text = "None";
      form.elements.milestone_id.options[0].text = "None";
    }
    configureWorkAttributes(form,issue);
    workEditor(form);
    if (!issue) await workTemplates(form);
  }
  form.onsubmit = event => {
    event.preventDefault();
    const submit = form.querySelector('[type="submit"]');
    if (submit.disabled) return;
    submit.disabled = true;
    run(async () => {
      try {
        const payload = titleOnly ? {title:form.elements.title.value} : itemPayload(form,issue);
        const type = form.elements.issue_type;
        if (issue && !type.disabled && type.value !== issue.issue_type) payload.issue_type = type.value;
        if (!titleOnly) {
          if (payload.issue_type === issue?.issue_type) delete payload.issue_type;
          if (payload.due_date === (issue?.due_date || "")) delete payload.due_date;
          else if (!payload.due_date) payload.due_date = null;
        }
        const response = await sendJson(issue ? issuesApi+"/"+issue.iid : issuesApi,payload,issue ? "PUT" : "POST");
        const result = await response.json();
        location.assign(workPath(result.iid));
      } catch (e) { submit.disabled = false; throw e; }
    });
  };
}

async function createWorkItemPage(project, modal = false) {
  const section = byId("issue-new-view"), panel = byId("work-create-panel"), form = byId("issue-create");
  const dialog = byId("work-dialog"), full = byId("work-full-page");
  workText(panel);
  if (project.archived || project.marked_for_deletion_on) {
    notice(wi("This project is read-only.","Этот проект доступен только для чтения."));
    return;
  }
  if (!form.onsubmit) await initWorkForm(form,project,null);
  full.href = workPath("new"); full.hidden = !modal;
  const close = () => {
    if (modal) dialog.close();
    else location.assign(workPath());
  };
  form.querySelector(".work-cancel").onclick = close;
  if (modal) {
    const opener = document.activeElement;
    dialog.append(panel);
    dialog.onclose = () => { section.append(panel); opener?.focus(); };
    if (!dialog.open) dialog.showModal();
  } else {
    section.hidden = false;
    workHeader(section);
    document.title = wi("New issue","Новая задача") + " · " + projectName;
  }
  form.elements.title.focus();
}

function workHeader(section) {
  const actions = byId("shell-breadcrumb-actions");
  if (!actions) return;
  const heading = section.querySelector(":scope > .work-heading");
  if (heading?.querySelector(".work-row")) {
    actions.classList.add("work-items","work-top-actions");
    actions.append(heading.querySelector(".work-row"));
    if (section.id === "issues-view") heading.hidden = true;
  }

}

async function issueList(project) {
  const section = byId("issues-view");
  section.hidden = false; workText(section);
  workHeader(section);
  document.title = wi("Work items","Задачи") + " · " + projectName;
  byId("manage-labels").href = projectPath+"?view=labels";
  byId("work-milestones").href = projectPath+"?view=milestones";
  const readOnly = repositoryLocation.has("listing-readonly");
  const create = byId("issue-new");
  create.hidden = readOnly || project.issues_enabled === false || project.archived || Boolean(project.marked_for_deletion_on);
  create.onclick = () => run(() => createWorkItemPage(project,true));
  const filter = byId("issue-filter"), list = byId("issue-list"), more = byId("more-issues");
  const state = filter.elements.state;
  const initial = new URLSearchParams(location.search);
  const pageSize = byId("issue-page-size");
  if (["20","50","100"].includes(initial.get("first_page_size"))) pageSize.value = initial.get("first_page_size");
  const stateOptions = {opened:wi("Open","Открытые"),closed:wi("Closed","Закрытые"),all:wi("All","Все")};

  if (readOnly) {
    byId("manage-labels").hidden = true;
    byId("work-milestones").hidden = true;
    for (const name of ["assignee_id", "milestone_id"]) filter.elements[name].disabled = true;
  } else {
    await Promise.all([choices(filter.elements.assignee_id,projectApi+"/members/all","username",null),
      choices(filter.elements.milestone_id,projectApi+"/milestones","title",null)]);
  }
  for (const field of ["search","labels","milestone_id","assignee_id","sort"])
    if (initial.has(field)) filter.elements[field].value = initial.get(field);
  state.value = initial.get("state") in stateOptions ? initial.get("state") : "opened";
  const chip = byId("issue-state-chip"), menu = byId("issue-state-menu");
  const term = filter.elements.search;
  term.dataset.testid = "filtered-search-term-input";
  term.setAttribute("aria-label",wi("Search","Поиск задач"));
  const stateLabel = () => {
    chip.querySelector("span").textContent = wi("State","Состояние");
    chip.querySelector("span:nth-child(2)").textContent = wi("is","=");
    byId("issue-state-name").textContent = stateOptions[state.value];
  };
  function hideMenu() { menu.hidden = true; chip.setAttribute("aria-expanded","false"); }
  function stateChoices() {
    menu.replaceChildren();
    for (const [key,value] of Object.entries(stateOptions)) {
      const button = node("button",value,menu); button.type = "button";
      button.onclick = () => {state.value = key; stateLabel(); hideMenu(); term.focus(); run(() => search(true));};
    }
    menu.hidden = false; chip.setAttribute("aria-expanded","true");
  }
  chip.dataset.testid = "filtered-search-token-segment";
  chip.onclick = () => {
    if (!menu.hidden) { hideMenu(); return; }
    if (state.value !== "all") { stateChoices(); return; }
    menu.replaceChildren();
    const button = node("button",wi("State","Состояние"),menu);
    button.type = "button"; button.onclick = stateChoices;
    menu.hidden = false; chip.setAttribute("aria-expanded","true");
  };
  section.addEventListener("keydown", event => {
    if (event.key === "Escape" && !menu.hidden) {hideMenu(); chip.focus();}
  });
  stateLabel();
  let generation = 0;
  async function search(pushState = false) {
    const version = ++generation;
    const query = new URLSearchParams();
    for (const [k,v] of new FormData(filter)) if (v) query.set(k,v);
    if (pushState || workItemPath) {
      const browserQuery = new URLSearchParams();
      browserQuery.set("sort",query.get("sort") || "created_date");
      browserQuery.set("state",state.value);
      for (const [key,value] of query) if (!browserQuery.has(key)) browserQuery.set(key,value);
      browserQuery.set("first_page_size",pageSize.value);
      window.history.replaceState(null,"",workPath()+"?"+browserQuery);
    }
    const sort = query.get("sort") || "created_date";
    query.set("order_by",sort.startsWith("updated") ? "updated_at" : "created_at");
    query.set("sort",sort.endsWith("asc") ? "asc" : "desc");
    query.set("per_page",pageSize.value);
    let next = 1;
    async function load() {
      query.set("page",String(next));
      more.disabled = true;
      try {
        const response = await requestApi(issuesApi+"?"+query,{cache:"no-store"});
        if (!response.ok) throw new Error("HTTP "+response.status);
        const data = await response.json();
        if (version !== generation) return;
        if (next === 1) list.replaceChildren();
        for (const issue of data) {
          const row = node("li","",list);
          row.dataset.testid = "issuable-container"; row.dataset.qaIssuableTitle = issue.title;
          const heading = node("div","",row);
          const icon = node("span","▣",heading); icon.className = "work-type-icon"; icon.title = wi("Issue","Задача");
          link(heading,issue.title,workPath(issue.iid));
          const meta = node("small",issue.references.full+" · "+wi("created ","создано ")+workTime(issue.created_at)+wi(" by "," · ")+issue.author.name,row);
          if (issue.confidential) meta.append(" · "+wi("Confidential","Конфиденциальная"));
          if (issue.labels.length || issue.assignee || issue.milestone) itemMetadata(issue,row);
        }
        next = response.headers.get("X-Next-Page");
        more.hidden = !next;
        const total = Number(response.headers.get("X-Total"));
        byId("issue-count").textContent = String(total)+" "+wi(total === 1 ? "item" : "items","эл.");
        byId("work-empty").hidden = Boolean(list.children.length);
      } finally { if (version === generation) more.disabled = false; }
    }
    more.onclick = () => run(load);
    await load();
  }

  pageSize.onchange = () => run(() => search(true));
  filter.onsubmit = event => { event.preventDefault(); hideMenu(); byId("work-filters").open = false; run(() => search(true)); };
  byId("issue-clear").onclick = () => { filter.reset(); state.value = "all"; stateLabel(); hideMenu(); run(() => search(true)); };
  await search();
}

async function workVotes(issue, url) {
  const area = byId("issue-votes");
  const me = await json("/api/v4/user");
  const awards = new URL(url+"/award_emoji",location.origin);
  awards.searchParams.set("per_page","100");
  const mine = new Map();
  let next = "1";
  while (next) {
    awards.searchParams.set("page",next);
    const response = await requestApi(awards,{cache:"no-store"});
    if (!response.ok) throw new Error("HTTP "+response.status);
    for (const award of await response.json()) {
      if (award.user.id === me.id) mine.set(award.name, award.id);
    }
    next = response.headers.get("X-Next-Page");
  }
  for (const [name,count,emoji] of [["thumbsup",issue.upvotes,"👍"],["thumbsdown",issue.downvotes,"👎"]]) {
    const added = mine.has(name);
    const button = node("button",emoji+" "+count,area);
    button.setAttribute("aria-label",name); button.setAttribute("aria-pressed",String(added));
    button.dataset.testid = "award-button";
    button.onclick = () => run(async () => {
      button.disabled = true;
      try {
        if (added) {
          const response = await requestApi(url+"/award_emoji/"+mine.get(name),{method:"DELETE"});
          if (!response.ok) throw new Error("HTTP "+response.status);
        } else await sendJson(url+"/award_emoji",{name});
        location.reload();
      } catch(e) { button.disabled = false; throw e; }
    });
  }
}

function workReference(value) {
  const reference = value.trim();
  const short = /^(.*?)#([1-9]\d*)$/.exec(reference);
  if (short) return {target_project_id:short[1] || parts.map(decodeURIComponent).join("/"),target_issue_iid:short[2]};
  let url;
  try { url = new URL(reference,location.origin); } catch { /* report invalid reference below */ }
  const match = url?.origin === location.origin && /^\/(.+)\/-(?:\/issues|\/work_items)\/([1-9]\d*)\/?$/.exec(url.pathname);
  if (match) return {target_project_id:decodeURIComponent(match[1]),target_issue_iid:match[2]};
  throw new Error(wi("Enter an issue URL or a reference such as project#1.","Введите URL задачи или ссылку в формате проект#1."));
}

async function workRelations(url, canManage) {
  const api = url+"/links", panel = byId("work-link-contents"), list = byId("work-link-list");
  const form = byId("work-link-form"), toggle = byId("work-link-toggle"), add = byId("work-link-add");
  const expand = open => {panel.hidden = !open; toggle.setAttribute("aria-expanded",String(open));};
  toggle.onclick = () => expand(panel.hidden);
  add.hidden = !canManage;
  add.onclick = () => { expand(true); form.hidden = false; form.elements.target.focus(); };
  byId("work-link-cancel").onclick = () => {form.reset(); form.hidden = true; add.focus();};
  async function refresh() {
    const related = await json(api);
    list.replaceChildren();
    byId("work-link-count").textContent = String(related.length);
    byId("work-link-empty").hidden = Boolean(related.length);
    for (const peer of related) {
      const row = node("li","",list);
      link(row,peer.title,peer.web_url);
      node("small",peer.references.full+" · "+(peer.state==="closed"?wi("Closed","Закрыта"):wi("Open","Открыта")),row);
      if (canManage) {
        const button = node("button",wi("Remove","Убрать"),row);
        button.type = "button"; button.dataset.testid = "remove-work-item-link";
        button.onclick = () => run(async () => {
          button.disabled = true;
          try {
            const result = await requestApi(api+"/"+peer.issue_link_id,{method:"DELETE"});
            if (!result.ok) throw new Error("HTTP "+result.status);
            await refresh();
          } finally { button.disabled = false; }
        });
      }
    }
  }
  form.onsubmit = event => {
    event.preventDefault();
    const button = form.querySelector("button[type=submit]");
    button.disabled = true;
    run(async () => {
      try {
        await sendJson(api,workReference(form.elements.target.value));
        form.reset(); form.hidden = true;
        await refresh();
      } finally { button.disabled = false; }
    });
  };
  await refresh();
  toggle.disabled = false;
}

function workNoteBodyAllowed(body, internal) {
  if (!internal || !/\]\(\s*\/uploads\/[a-f0-9]{32}\//i.test(body)) return true;
  notice(wi("Remove project uploads before saving an internal note.","Уберите загрузки проекта перед сохранением внутренней заметки."));
  return false;
}

function workNoteActions(note, issuePath, meta, body, row, refresh) {
  const path = issuePath+"/notes/"+note.id;
  const menu = node("details","",meta);
  menu.className = "work-overflow";
  const toggle = node("summary","⋯",menu);
  toggle.setAttribute("aria-label",wi("More actions","Другие действия"));
  const actions = node("div","",menu);
  const edit = node("button",wi("Edit comment","Изменить комментарий"),actions);
  const remove = node("button",wi("Delete comment","Удалить комментарий"),actions);
  edit.type = remove.type = "button";
  edit.onclick = () => {
    menu.open = false;
    menu.hidden = body.hidden = true;
    const form = node("form","",row);
    form.className = "work-note-edit";
    form.dataset.internalUpload = issuePath+"/uploads";
    form.dataset.internalNote = String(note.internal === true);
    const input = node("textarea","",form);
    input.value = note.body;
    input.required = true;
    input.maxLength = 16384;
    mountProjectMarkdownEditor(input,wi("Edit comment","Изменить комментарий"));
    const buttons = node("div","",form);
    buttons.className = "work-note-buttons";
    const save = node("button",wi("Save comment","Сохранить комментарий"),buttons);
    save.type = "submit";
    save.className = "work-primary";
    const cancel = node("button",wi("Cancel","Отмена"),buttons);
    cancel.type = "button";
    cancel.onclick = () => {
      form.remove();
      menu.hidden = body.hidden = false;
      toggle.focus();
    };
    form.onsubmit = event => {
      event.preventDefault();
      const text = input.value;
      if (save.disabled || !text.trim() || !workNoteBodyAllowed(text,note.internal === true)) return;
      input.readOnly = save.disabled = cancel.disabled = true;
      run(async () => {
        try {
          await sendJson(path,{body:text},"PUT");
          await refresh();
        } finally { input.readOnly = save.disabled = cancel.disabled = false; }
      });
    };
    input.focus();
  };
  remove.onclick = () => {
    menu.open = false;
    if (!window.confirm(wi("Delete comment?","Удалить комментарий?"))) return;
    edit.disabled = remove.disabled = true;
    run(async () => {
      try {
        const response = await requestApi(path,{method:"DELETE"});
        if (!response.ok) throw new Error("HTTP "+response.status);
        await refresh();
      } finally { edit.disabled = remove.disabled = false; }
    });
  };
}

function workNoteReply(note, path, meta, row, refresh) {
  const button = node("button",wi("Reply to comment","Ответить на комментарий"),meta);
  button.type = "button";
  button.onclick = () => {
    button.hidden = true;
    const form = node("form","",row);
    form.className = "work-note-edit";
    form.dataset.internalUpload = path+"/uploads";
    form.dataset.internalNote = String(note.internal === true);
    const input = node("textarea","",form);
    input.required = true;
    input.maxLength = 16384;
    mountProjectMarkdownEditor(input,wi("Reply","Ответ"));
    const actions = node("div","",form);
    actions.className = "work-note-buttons";
    const submit = node("button",wi("Reply","Ответить"),actions);
    submit.type = "submit";
    submit.className = "work-primary";
    const cancel = node("button",wi("Cancel","Отмена"),actions);
    cancel.type = "button";
    cancel.onclick = () => {
      form.remove();
      button.hidden = false;
      button.focus();
    };
    form.onsubmit = event => {
      event.preventDefault();
      const body = input.value;
      if (submit.disabled || !body.trim() || !workNoteBodyAllowed(body,note.internal === true)) return;
      input.readOnly = submit.disabled = cancel.disabled = true;
      run(async () => {
        try {
          await sendJson(path+"/discussions/"+encodeURIComponent(note.discussion_id)+"/notes",{body});
          await refresh();
        } finally { input.readOnly = submit.disabled = cancel.disabled = false; }
      });
    };
    input.focus();
  };
}

async function renderIssue(iid) {
  const url = issuesApi + "/" + encodeURIComponent(iid);
  const [issue,project] = await Promise.all([json(url),json(projectApi)]);
  const membership = effectiveLevel(project);
  const readOnlyWorkItem = repositoryLocation.has("work-item-readonly");
  if (!readOnlyWorkItem && typeof dashboard !== "undefined") dashboard.recordView?.("issue",issue.project_id,issue.iid);
  const section = byId("issue-view");
  section.dataset.uploadProject = project.id;
  section.hidden = false; workText(section);
  workHeader(section);
  const readOnly = readOnlyWorkItem || Boolean(project.archived || project.marked_for_deletion_on);
  const canComment = !repositoryLocation.has("guest") && !project.archived && !project.marked_for_deletion_on;
  const canMarkInternal = canComment && membership >= 20;
  const editable = issue.user_permissions.can_update && !readOnly;
  const reporterOrdinaryIssue = !readOnly && !issue.confidential && membership === 20;
  const canChangeState = editable || reporterOrdinaryIssue;
  if (issue.user_permissions.can_delete && !readOnly) {
    const action = byId("issue-delete"), dialog = byId("issue-delete-dialog");
    const confirm = byId("issue-delete-confirm");
    action.hidden = false; action.textContent = wi("Delete issue","Удалить задачу");
    action.onclick = () => { byId("issue-actions").open = false; dialog.showModal(); byId("issue-delete-cancel").focus(); };
    byId("issue-delete-cancel").onclick = () => dialog.close();
    confirm.onclick = () => run(async () => {
      confirm.disabled = true;
      try {
        const res = await requestApi(url,{method:"DELETE"});
        if (!res.ok) throw new Error("HTTP "+res.status);
        location.assign(workPath());
      } finally {confirm.disabled = false;}
    });
  }
  document.title = issue.title + " (#"+issue.iid+") · Issue · "+project.path_with_namespace;
  byId("issue-title").textContent = issue.title;
  const status = byId("issue-status");
  const {mountStatusBadge} = await loadGitLabUI("issuable");
  const updateBadge = mountStatusBadge(node("span","",status), {issuableType:"issue", state:issue.state, archived:project.archived});
  const author = link(status,issue.author.name,issue.author.web_url);
  const created = {
    incident:wi("Incident created ","Инцидент создан "),
    task:wi("Task created ","Подзадача создана "),
  }[issue.issue_type] || wi("Issue created ","Задача создана ");
  author.before(" "+created+workTime(issue.created_at)+wi(" by "," · "));
  author.dataset.testid = "work-item-author";
  if (issue.confidential) status.append(" · "+wi("Confidential","Конфиденциальная"));
  await workProse(byId("issue-description"),issue.description);
  if (!readOnlyWorkItem) {
    run(() => workVotes(issue,url));
    todoButton(byId("issue-todo"),url);
    subscriptionButton(byId("issue-todo").parentElement,url,issue.subscribed,wi);
  } else {
    byId("issue-actions").hidden = true;
  }
  const form = byId("issue-update"), edit = byId("issue-edit");
  const detail = section.querySelector(".work-detail-layout");
  function toggleEdit(open, field = "description") {
    form.hidden = !open; detail.hidden = open;
    if (open) {
      const input = form.elements[field];
      if (input.closest("label")?.hidden) input.closest(".work-widget").querySelector("button")?.click();
      input.focus();
    } else edit.focus();
  }
  const metadata = byId("issue-metadata");
  function attribute(label, field, render, inlineEdit) {
    const widget = node("div","",metadata); widget.className = "work-widget";
    const heading = node("div","",widget); heading.className = "work-heading";
    node("strong",label,heading);
    const text = node("div","",widget);
    const refresh = () => {
      text.replaceChildren();
      render(text);
    };
    const canEdit = editable && (field==="due_date" || issue.user_permissions.can_set_issue_metadata);
    if (canEdit || (field==="assignee_id" && reporterOrdinaryIssue)) {
      const button = node("button",wi("Edit","Изменить"),heading); button.type = "button";
      if (inlineEdit) inlineEdit(widget, button, refresh);
      else button.onclick = () => toggleEdit(true,field);
    }
    refresh();
  }
  const none = wi("None","Нет");
  const assigneeLabel = wi("Assignee","Исполнитель");
  attribute(assigneeLabel,"assignee_id",el => {
    if (issue.assignee) link(el,wi(issue.assignee.name,"Исполнитель · "+issue.assignee.username),issue.assignee.web_url);
    else el.textContent = none;
  }, (widget, button, refresh) => {
    const picker = node("select","",widget);
    picker.setAttribute("aria-label",assigneeLabel);
    picker.hidden = true;
    picker.add(new Option(none,"0"));
    button.setAttribute("aria-expanded","false");
    const toggle = open => {
      picker.hidden = !open;
      button.setAttribute("aria-expanded",String(open));
      (open ? picker : button).focus();
    };
    picker.addEventListener("keydown", event => {
      if (event.key === "Escape" && !picker.disabled) toggle(false);
    });
    button.onclick = () => run(async () => {
      if (!picker.hidden) { toggle(false); return; }
      button.disabled = true;
      try {
        picker.replaceChildren(new Option(none,"0"));
        await choices(picker,projectApi+"/members/all","username",issue.assignee);
        const paginate = picker.onchange;
        picker.onchange = () => {
          if (picker.value === "more") { paginate(); return; }
          const previous = String(issue.assignee?.id || 0);
          if (picker.value === previous) return;
          run(async () => {
            button.disabled = picker.disabled = true;
            try {
              const response = await sendJson(url,{assignee_id:Number(picker.value)},"PUT");
              issue.assignee = (await response.json()).assignee;
              const control = form.elements.assignee_id;
              if (issue.assignee && !Array.from(control.options).some(option => option.value === String(issue.assignee.id))) {
                control.add(new Option(issue.assignee.username,issue.assignee.id));
              }
              control.value = String(issue.assignee?.id || 0);
              control.dispatchEvent(new Event("input"));
              refresh();
              button.disabled = false;
              toggle(false);
            } catch (error) {
              picker.value = previous;
              throw error;
            } finally { button.disabled = picker.disabled = false; }
          });
        };
        toggle(true);
      } finally { button.disabled = false; }
    });
  });
  attribute(wi("Labels","Метки"),"labels",el => {
    for (const label of issue.labels) {
      const item = readOnlyWorkItem ? node("span",label,el)
        : link(el,label,workPath()+"?"+new URLSearchParams({labels:label}));
      item.className = "issue-label";
    }
    if (!issue.labels.length) el.textContent = none;
  });
  attribute(wi("Milestone","Этап"),"milestone_id",el => {
    if (issue.milestone && !readOnlyWorkItem) link(el,issue.milestone.title,projectPath+"?milestone="+issue.milestone.id);
    else el.textContent = issue.milestone?.title || none;
  });
  attribute(wi("Dates","Даты"),"due_date",el => { el.textContent = wi("Due: ","Срок: ")+(issue.due_date || none); });
  if (editable || reporterOrdinaryIssue) {
    await initWorkForm(form,project,issue,!editable);
    edit.hidden = false;
    edit.onclick = () => toggleEdit(true,editable ? "description" : "title");
    form.querySelector(".work-cancel").onclick = () => toggleEdit(false);
    if (params.get("edit") === "true") toggleEdit(true);
  }
  async function loadRelatedReviews() {
    const related = byId("issue-review-list");
    await issuePages(url+"/related_merge_requests",related,byId("more-issue-reviews"),(mr,row)=>{
      link(row,"!"+mr.iid+" "+mr.title,mr.web_url);
    });
    byId("issue-reviews").hidden = !related.children.length;
  }
  if (!readOnlyWorkItem || repositoryLocation.has("guest")) await loadRelatedReviews();
  if (!repositoryLocation.has("guest")) {
    run(() => workRelations(url,!readOnly && membership >= 20));
  }
  const noteForm = byId("issue-note");
  noteForm.dataset.internalUpload = url+"/uploads";
  const noteBody = noteForm.elements.body, visibility = noteForm.elements.internal;
  visibility.checked = false;
  visibility.disabled = !canMarkInternal;
  byId("issue-note-visibility").hidden = !canMarkInternal;
  if (canComment) workEditor(noteForm,noteBody);
  const comment = noteForm.querySelector(".work-primary");
  function updateComment() {
    comment.disabled = Boolean(noteForm.dataset.uploading || noteForm.dataset.submitting) || !noteBody.value.trim();
    comment.textContent = visibility.checked ? wi("Add internal note","Добавить внутреннюю заметку") : wi("Comment","Добавить комментарий");
  }
  noteBody.addEventListener("input",updateComment);
  visibility.addEventListener("change",updateComment);
  updateComment();
  noteForm.onsubmit = event => {
    event.preventDefault();
    const body = noteBody.value, internal = visibility.checked;
    if (!canComment || comment.disabled || (internal && !canMarkInternal) || !workNoteBodyAllowed(body,internal)) return;
    noteBody.readOnly = visibility.disabled = true;
    noteForm.dataset.submitting = "true";
    updateComment();
    run(async () => {
      try {
        const response = await sendJson(url+"/notes",{body,internal});
        const note = await response.json();
        if ((note.internal === true) !== internal) {
          throw new Error(wi("The server returned a different note visibility.","Сервер вернул заметку с другим уровнем видимости."));
        }
        location.reload();
      } catch (error) {
        noteBody.readOnly = false;
        visibility.disabled = !canMarkInternal;
        delete noteForm.dataset.submitting;
        updateComment();
        throw error;
      }
    });
  };
  noteForm.hidden = !canComment;
  const viewerId = canComment && membership < 40 ? (await json("/api/v4/user")).id : null;
  const sort = byId("work-note-sort");
  const activity = byId("work-activity");
  const summary = activity.querySelector("summary");
  let filter = "ALL_NOTES";
  const labels = {ALL_NOTES:wi("All activity","Вся активность"),ONLY_COMMENTS:wi("Comments only","Только комментарии"),ONLY_HISTORY:wi("History only","Только история")};
  const options = activity.querySelector("div");
  function showNotes() {
    for (const row of byId("issue-notes").children) {
      row.hidden = filter !== "ALL_NOTES" && (filter === "ONLY_HISTORY") !== (row.dataset.system === "true");
    }
  }
  for (const [value,label] of Object.entries(labels)) {
    const button = node("button",label,options);
    button.type = "button"; button.dataset.testid = "listbox-item-"+value;
    button.onclick = () => {filter=value; summary.textContent=label; activity.open=false; showNotes();};
  }
  summary.textContent = labels[filter];
  async function loadNotes() {
    const replies = new Map(), waiting = new Map();
    await issuePages(url+"/activity?sort="+encodeURIComponent(sort.value),byId("issue-notes"),byId("more-notes"),(note,row)=>{
      row.id = "note_"+note.id;
      row.dataset.testid = "note-wrapper"; row.dataset.system = String(note.system);
      const meta = node("div","",row);
      meta.className = "work-note-meta";
      node("strong",note.author.name || note.author.username,meta).dataset.testid = "author-name";
      node("small",workTime(note.created_at),meta);
      if (note.internal === true) {
        const badge = node("span",wi("Internal note","Внутренняя заметка"),meta);
        badge.className = "work-internal-note";
        badge.dataset.testid = "internal-note-indicator";
      }
      const body = node("div","",row); body.className = "work-prose";
      body.dataset.testid = note.system ? "system-note-content" : "work-item-note-body";
      run(()=>workProse(body,note.body));
      const refresh = () => Promise.all(note.internal ? [loadNotes()] : [loadNotes(),loadRelatedReviews()]);
      if (canComment && note.discussion_id && note.discussion_root_id === note.id) {
        workNoteReply(note,url,meta,row,refresh);
      }
      if (!note.system && canComment && (membership >= 40 || note.author.id === viewerId)) {
        workNoteActions(note,url,meta,body,row,refresh);
      }
      if (note.discussion_root_id === note.id) {
        const list = node("ul","",row);
        list.className = "work-note-replies";
        list.append(...(waiting.get(note.id) || []));
        waiting.delete(note.id);
        replies.set(note.id,list);
      } else if (note.discussion_root_id) {
        const list = replies.get(note.discussion_root_id);
        if (list) list.append(row);
        else {
          const pending = waiting.get(note.discussion_root_id) || [];
          pending.push(row);
          waiting.set(note.discussion_root_id,pending);
        }
      }
      row.hidden = filter !== "ALL_NOTES" && (filter === "ONLY_HISTORY") !== note.system;
    });
  }
  sort.onchange = () => run(loadNotes);
  if (canChangeState) {
    const state = byId("issue-state"), bottom = node("button","",noteForm.querySelector(".work-note-buttons"));
    bottom.type = "button";
    let closed;
    function showState(value) {
      closed = value === "closed";
      updateBadge(value);
      state.textContent = bottom.textContent = closed
        ? wi("Reopen issue","Открыть задачу повторно")
        : wi("Close issue","Закрыть задачу");
    }
    showState(issue.state);
    state.hidden = false;
    state.onclick = bottom.onclick = () => run(async () => {
      if (state.disabled) return;
      state.disabled = bottom.disabled = true;
      try {
        const response = await sendJson(url,{state_event:closed ? "reopen" : "close"},"PUT");
        showState((await response.json()).state);
        await loadNotes();
      } finally { state.disabled = bottom.disabled = false; }
    });
  }
  await loadNotes();
}

async function dashboardWorkItems(group) {
  const section = byId("global-work"), form = byId("global-work-filter"), menu = byId("global-token-menu");
  const editor = byId("global-token-value"), input = editor.elements.value, tokens = byId("global-work-tokens");
  const list = byId("global-work-list"), message = byId("global-work-message"), states = byId("global-work-states");
  const direction = byId("global-direction"), prev = byId("global-prev"), next = byId("global-next");
  const filters = {author_username:wi("Author","Автор"),assignee_username:wi("Assignee","Исполнитель"),
    labels:wi("Label","Метка"),milestone:wi("Milestone","Этап")};
  const base = group ? "/api/v4/groups/"+encodeURIComponent(group) : "/api/v4";
  const pagePath = group ? "/groups/"+group.split("/").map(encodeURIComponent).join("/")+"/-/work_items" : "/dashboard/work_items";
  const captions = {opened:wi("Open","Открытые"),closed:wi("Closed","Закрытые"),all:wi("All","Все")};
  let state, sort, ascending, values, search, page, editing;
  let version = 0;
  section.hidden = false; workText(section);
  document.title = wi("Work items","Задачи");
  function readUrl() {
    const q = new URLSearchParams(location.search);
    state = Object.hasOwn(captions,q.get("state")) ? q.get("state") : "opened";
    const ceSort = q.get("sort") || "created_date";
    ascending = ceSort.endsWith("_asc");
    sort = ceSort.startsWith("updated") ? "updated_desc" : ceSort.startsWith("due") ? "due_date" : "created_date";
    form.elements.sort.value = sort;
    form.elements.search.value = search = q.get("search") || "";
    values = {author_username:q.get("author_username") || "", assignee_username:q.get("assignee_username[]") || q.get("assignee_username") || "",
      labels:[...q.getAll("label_name[]"),...q.getAll("labels")].filter(Boolean).join(","),milestone:q.get("milestone") || ""};
    page = Math.max(1,Math.min(1000000,Number.parseInt(q.get("page") || "1",10) || 1));
  }
  function currentUrl(targetState = state) {
    const sortName = ascending ? {created_date:"created_asc",updated_desc:"updated_asc",due_date:"due_date_asc"}[sort] : sort;
    const q = new URLSearchParams({sort:sortName,state:targetState});
    if (values.author_username) q.set("author_username",values.author_username);
    if (values.assignee_username) q.set("assignee_username[]",values.assignee_username);
    for (const label of values.labels.split(",").map(s=>s.trim()).filter(Boolean)) q.append("label_name[]",label);
    if (search) q.set("search",search);
    if (values.milestone) q.set("milestone",values.milestone);
    if (page > 1) q.set("page",String(page));
    return pagePath+"?"+q.toString().replace(/%5B%5D=/gi,"[]=");
  }
  function navigate(resetPage = true) {
    if (resetPage) page = 1;
    window.history.pushState(null,"",currentUrl());
    return refresh();
  }
  async function refresh() {
    const request = ++version;
    list.replaceChildren(); message.replaceChildren(); tokens.replaceChildren(); states.replaceChildren();
    prev.hidden = next.hidden = true;
    form.elements.sort.value = sort;
    direction.textContent = ascending ? "↑" : "↓";
    direction.setAttribute("aria-label",wi("Sort direction: ","Порядок: ")+(ascending ? wi("Ascending","по возрастанию") : wi("Descending","по убыванию")));
    const counts = {};
    for (const [key,label] of Object.entries(captions)) {
      const tab = link(states,label,currentUrl(key));
      if (state===key) tab.setAttribute("aria-current","page");
      counts[key] = node("span","",tab);
      tab.onclick = event => { if (event.ctrlKey || event.metaKey || event.shiftKey) return; event.preventDefault(); state=key; run(navigate); };
    }
    const api = new URLSearchParams({scope:"all",state,order_by:{created_date:"created_at",updated_desc:"updated_at",due_date:"due_date"}[sort],
      sort:ascending?"asc":"desc",per_page:"20",page:String(page)});
    for (const [key,label] of Object.entries(filters)) if (values[key]) {
      api.set(key,values[key]);
      const token = node("button",label+" = "+values[key]+" ×",tokens);
      token.type = "button";
      token.setAttribute("aria-label",wi("Remove ","Удалить ")+label+" "+values[key]);
      token.onclick = () => { values[key]=""; run(navigate); };
    }
    if (search) api.set("search",search);
    if (!group && !search && !Object.values(values).some(Boolean)) {
      message.textContent = wi("Please select at least one filter to see results","Выберите хотя бы один фильтр для просмотра результатов");
      return;
    }
    const [response,stats] = await Promise.all([requestApi(base+"/issues?"+api,{cache:"no-store"}),json(base+"/issues_statistics?"+api)]);
    if (!response.ok) throw new Error("HTTP "+response.status);
    const items = await response.json();
    if (version !== request) return;
    for (const [key,count] of Object.entries(counts)) count.textContent = stats.statistics.counts[key];
    for (const issue of items) {
      const row = node("li","",list);
      row.dataset.testid = "issuable-container"; row.dataset.qaIssuableTitle = issue.title;
      link(row,issue.title,issue.web_url);
      node("small",issue.references.full+" · "+workTime(issue.created_at),row);
    }
    if (!items.length) {
      const image = document.createElement("img"); image.src="/assets/work-item-empty.svg"; image.alt=""; image.width=image.height=144; message.append(image);
      node("h3",wi("No results found","Ничего не найдено"),message);
      node("p",wi("Edit your search and try again.","Измените поисковый запрос и попробуйте снова."),message);
    }
    prev.hidden = !response.headers.get("X-Prev-Page"); next.hidden = !response.headers.get("X-Next-Page");
  }
  for (const button of menu.querySelectorAll("button")) {
    const key = button.dataset.filter;
    button.textContent = filters[key];
    button.onclick = () => {
      editing=key; menu.open=false; editor.hidden=false;
      editor.querySelector("span").textContent=filters[key]; input.value=values[key]; input.focus();
    };
  }
  editor.onsubmit = event => {
    event.preventDefault(); values[editing]=input.value.trim(); editor.hidden=true; run(navigate);
  };
  editor.querySelector("button[type=button]").onclick = () => {editor.hidden=true; form.elements.search.focus();};
  form.onsubmit = event => {event.preventDefault(); search=form.elements.search.value.trim(); run(navigate);};
  form.elements.sort.onchange = () => {sort=form.elements.sort.value;run(navigate);};
  direction.onclick = () => {ascending=!ascending;run(navigate);};
  prev.onclick = () => {page--;run(()=>navigate(false));};
  next.onclick = () => {page++;run(()=>navigate(false));};
  window.addEventListener("popstate",()=>{readUrl();run(refresh);});
  const projectSearch = byId("global-project-search"), projects = byId("global-project-list");
  let projectRequest = 0;
  async function findProjects() {
    const seq = ++projectRequest;
    const q = new URLSearchParams({membership:"true",per_page:"20",search:projectSearch.value});
    if (group) q.set("include_subgroups","true");
    const matches = await json(base+"/projects?"+q);
    if (seq !== projectRequest) return;
    projects.replaceChildren();
    for (const p of matches.filter(p=>p.issues_enabled !== false && !p.archived && !p.marked_for_deletion_on))
      link(node("li","",projects),p.path_with_namespace, new URL(p.web_url).pathname+"/-/work_items/new");
  }
  section.querySelector(".global-projects").ontoggle = event=>{if (event.target.open) run(findProjects);};
  projectSearch.oninput = ()=>run(findProjects);
  readUrl();
  window.history.replaceState(null,"",currentUrl());
  await refresh();
}
