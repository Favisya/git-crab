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
