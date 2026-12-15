"use strict";

function snippetRoute() {
  const match = /^(?:(?<project>\/.+))?\/-\/snippets(?:\/(?<item>new|[1-9]\d*)(?<edit>\/edit)?)?\/?$/.exec(location.pathname);
  if (match) return () => snippetsPage(match.groups);
  if (["/dashboard/snippets","/explore/snippets"].includes(location.pathname)) {
    return () => snippetsPage({public:location.pathname.startsWith("/explore/")});
  }
  return null;
}

async function snippetsPage(route) {
  const section=byId("snippets-page");
  section.hidden=false;
  workText(section);
  const title=byId("snippets-heading"), list=byId("snippets-list"), search=byId("snippets-search");
  const prefix=route.project || "";
  const project=prefix?prefix.slice(1).split("/").map(decodeURIComponent).join("/"):"";
  const api=project?"/api/v4/projects/"+encodeURIComponent(project)+"/snippets":"/api/v4/snippets";
  const root=prefix+"/-/snippets";
  const canEdit=repositoryLocation.has("editable-snippet");
  const create=byId("snippet-new-action");
  create.href=root+"/new";
  create.hidden=Boolean(route.item || !canEdit);
  if (!route.item) {
    title.textContent=wi("Snippets","Сниппеты");
    document.title=title.textContent;
    search.hidden=false;
    const input=search.elements.search;
    input.value=params.get("search") || "";
    async function refresh() {
      const q=new URLSearchParams({public:String(Boolean(route.public))});
      if (project) q.set("project",project);
      if (input.value.trim()) q.set("search",input.value.trim());
      await issuePages("/api/ui/snippets?"+q,list,byId("more-snippets"),(item,row)=>{
        link(row,item.title,item.web_url);
        node("small",item.author.username+" · "+item.visibility,row);
      });
      if (!list.children.length) node("li",wi("No snippets found.","Сниппеты не найдены."),list);
    }
    search.onsubmit=event=>{
      event.preventDefault();
      const query=new URLSearchParams();
      if (input.value.trim()) query.set("search",input.value.trim());
      history.replaceState(null,"",location.pathname+(query.size?"?"+query:""));
      run(refresh);
    };
    await refresh();
    return;
  }
  const editing=Boolean(route.edit || route.item==="new");
  const item=route.item==="new"?null:await json(api+"/"+route.item);
  title.textContent=item?.title || wi("New snippet","Новый сниппет");
  document.title=title.textContent;
  if (editing) {
    await snippetForm(api,root,item);
    return;
  }
  const metadata=byId("snippet-metadata");
  metadata.hidden=false;
  node("small",item.author.username+" · "+item.visibility,metadata);
  const description=byId("snippet-description");
  await workProse(description,item.description || "");
  description.hidden=!item.description;
  const actions=byId("snippet-actions");
  actions.hidden=false;
  if (canEdit) {
    link(actions,wi("Edit","Изменить"),root+"/"+item.id+"/edit").dataset.testid="edit-snippet-button";
  }
  if (repositoryLocation.has("deletable-snippet")) {
    const remove=node("button",wi("Delete","Удалить"),actions);
    remove.type="button";
    remove.dataset.testid="delete-snippet-button";
    remove.onclick=()=>run(async()=>{
      if (!window.confirm(wi("Delete this snippet?","Удалить этот сниппет?"))) return;
      await sendJson(api+"/"+item.id,undefined,"DELETE");
      location.assign(prefix?root:"/dashboard/snippets");
    });
  }
  const clone=byId("snippet-clone");
  clone.hidden=false;
  for (const [label,url,kind] of [["HTTPS",item.http_url_to_repo,"http"],["SSH",item.ssh_url_to_repo,"ssh"]]) {
    if (!url) continue;
    const field=node("label",label,clone);
    const input=node("input","",field);
    input.value=url; input.readOnly=true;
    input.dataset.testid="snippet-clone-"+kind;
    input.onclick=()=>input.select();
  }
  const contents=await snippetContents(item);
  for (const file of contents) {
    const card=node("section","",byId("snippet-content"));
    card.className="panel snippet-file";
    const header=node("div","",card);
    header.className="work-heading";
    const heading=node("h2",file.path,header);
    heading.dataset.testid="snippet-file-name";
    link(header,wi("Download","Скачать"),file.url).setAttribute("download","");
    if (file.content!==null) {
      const copy=node("button",wi("Copy contents","Скопировать содержимое"),header);
      copy.type="button";
      copy.onclick=()=>run(()=>navigator.clipboard.writeText(file.content));
      node("pre",file.content,card).dataset.testid="snippet-file-content";
    }
  }
}

async function snippetContents(item) {
  return Promise.all(item.files.map(async file=>{
    const response=await requestApi(file.raw_url,{cache:"no-store"});
    if (!response.ok) throw new Error("HTTP "+response.status);
    const bytes=await response.arrayBuffer();
    let content=null;
    try {
      const decoded=new TextDecoder("utf-8",{fatal:true}).decode(bytes);
      if (!decoded.includes("\0")) content=decoded;
    } catch {}
    return {path:file.path,url:file.raw_url,content};
  }));
}

async function snippetForm(api,root,item) {
  const form=byId("snippet-form"), rows=byId("snippet-edit-files");
  form.hidden=false;
  form.elements.title.value=item?.title || "";
  form.elements.description.value=item?.description || "";
  form.elements.visibility.value=item?.visibility || "private";
  byId("snippet-cancel").href=item?item.web_url:root;
  const old=item?await snippetContents(item):[];
  const table=new Map();
  function add(original) {
    const row=node("fieldset","",rows);
    row.className="snippet-file";
    const filename=node("label",wi("File name","Имя файла"),row);
    const name=node("input","",filename);
    name.value=original?.path || "";
    name.required=true; name.maxLength=255;
    name.dataset.testid="snippet-file-name-input";
    const body=node("label",wi("File content","Содержимое файла"),row);
    const content=node("textarea","",body);
    content.value=original?.content ?? "";
    content.dataset.testid="snippet-file-content-input";
    content.required=original?.content!==null;
    content.disabled=original?.content===null;
    if (content.disabled) body.firstChild.textContent=wi("Binary file","Двоичный файл");
    const remove=node("button",wi("Remove file","Удалить файл"),row);
    remove.type="button";
    remove.onclick=()=>{table.delete(row);row.remove();};
    table.set(row,{name,content,original});
  }
  for (const file of old) add(file);
  if (!old.length) add(null);
  byId("snippet-add-file").onclick=()=>add(null);
  form.onsubmit=event=>{
    event.preventDefault();
    run(async()=>{
      if (!table.size || table.size>10) throw new Error(wi("Add 1 to 10 files.","Добавьте от 1 до 10 файлов."));
      const current=Array.from(table.values());
      const files=current.map(({name,content})=>({file_path:name.value,content:content.value}));
      if (item) {
        const keep=new Set(current.map(row=>row.original?.path));
        const actions=old.filter(file=>!keep.has(file.path)).map(file=>({action:"delete",file_path:file.path}));
        for (const {name,content,original} of current) {
          if (!original) actions.push({action:"create",file_path:name.value,content:content.value});
          else if (original.path!==name.value) {
            const change={action:"move",previous_path:original.path,file_path:name.value};
            if (!content.disabled && content.value!==original.content) change.content=content.value;
            actions.push(change);
          } else if (!content.disabled && content.value!==original.content) {
            actions.push({action:"update",file_path:name.value,content:content.value});
          }
        }
        files.splice(0,files.length,...actions);
      }
      const fields={title:form.elements.title.value,description:form.elements.description.value,visibility:form.elements.visibility.value};
      if (files.length) fields.files=files;
      const submit=form.querySelector("[type=submit]");
      submit.disabled=true;
      try {
        const saved=await (await sendJson(item?api+"/"+item.id:api,fields,item?"PUT":"POST")).json();
        location.assign(saved.web_url);
      } finally {submit.disabled=false;}
    });
  };
}
