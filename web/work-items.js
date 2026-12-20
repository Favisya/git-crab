"use strict";

// The surrounding application is loaded before page initialization.
function wi(en, ru) {
  return /^ru\b/i.test(document.documentElement.lang) ? ru : en;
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

async function groupWorkItems(group) {
  const section = byId("global-work"), form = byId("global-work-filter"), menu = byId("global-token-menu");
  const editor = byId("global-token-value"), input = editor.elements.value, tokens = byId("global-work-tokens");
  const list = byId("global-work-list"), message = byId("global-work-message"), states = byId("global-work-states");
  const direction = byId("global-direction"), prev = byId("global-prev"), next = byId("global-next");
  const filters = {author_username:wi("Author","Автор"),assignee_username:wi("Assignee","Исполнитель"),
    labels:wi("Label","Метка"),milestone:wi("Milestone","Этап")};
  const base = "/api/v4/groups/"+encodeURIComponent(group);
  const pagePath = "/groups/"+group.split("/").map(encodeURIComponent).join("/")+"/-/work_items";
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
    q.set("include_subgroups","true");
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
