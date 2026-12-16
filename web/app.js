"use strict";

const byId = id => document.getElementById(id);
const pathParts = location.pathname.split("/").filter(Boolean);
const separator = pathParts.indexOf("-");
const wikiPath = separator >= 2 && pathParts[separator + 1] === "wikis";
const workItemPath = separator >= 2 && ["work_items", "issues"].includes(pathParts[separator + 1]);
const mergeRequestPath = separator >= 2 && pathParts[separator + 1] === "merge_requests";
const forkPath = separator >= 2 && pathParts[separator + 1] === "forks";
const forkNew = forkPath && pathParts[separator + 2] === "new";
const releasePath = separator >= 2 && pathParts[separator + 1] === "releases";
const releaseRoute = releasePath ? pathParts.slice(separator + 2) : [];
const releaseNew = releaseRoute.length === 1 && releaseRoute[0] === "new";
const releaseEdit = releaseRoute.length > 1 && releaseRoute.at(-1) === "edit";
const params = new URLSearchParams(releasePath ? "" : location.search);
const parts = separator >= 2 ? pathParts.slice(0,separator) : pathParts;
const repositoryLocation = new URLSearchParams(document.querySelector('meta[name="repository-location"]')?.content);
const repositoryPath = repositoryLocation.has("view");
if (repositoryLocation.has("guest")) document.body.dataset.repositoryGuest = "true";
if (repositoryPath) {
  for (const key of ["view", "path", "ref", "sha"]) {
    if (repositoryLocation.has(key)) params.set(key, repositoryLocation.get(key));
  }
  if (repositoryLocation.get("view") === "compare") {
    for (const key of ["from", "to", "from_project_id", "straight"]) {
      if (repositoryLocation.has(key)) params.set(key, repositoryLocation.get(key));
    }
  }
}
if (wikiPath) {
  const page = pathParts.slice(separator + 2).map(decodeURIComponent).join("/");
  if (!page || page === "pages") params.set("view", page ? "wiki-pages" : "wiki");
  else params.set("wiki",page);
}
if (workItemPath) {
  const item = pathParts[separator + 2];
  if (item && item !== "new") params.set("issue", item);
  else params.set("view", item ? "issue-new" : "issues");
}
if (mergeRequestPath) {
  const number = pathParts[separator + 2];
  if (!number || number === "new") params.set("view", "reviews");
  else params.set("review", number);
}
if (forkPath) params.set("view", "forks");
if (releasePath) {
  const tag = (releaseEdit ? releaseRoute.slice(0,-1) : releaseRoute).map(decodeURIComponent).join("/");
  if (tag && !releaseNew) params.set("release", tag);
  else params.set("view", "releases");
}
if (separator >= 2 && ["pipelines", "jobs"].includes(pathParts[separator + 1])) {
  const number = pathParts[separator + 2];
  if (number) params.set(pathParts[separator + 1] === "jobs" ? "job" : "pipeline", number);
  else params.set("view", "pipelines");
}
const namespacePath = parts.slice(0,-1).map(decodeURIComponent).join("/");
const projectName = parts.at(-1) || "";
const projectPath = parts.length >= 2 ? "/" + parts.join("/") : "";
const nativeProject = "/api/projects/" + encodeURIComponent(namespacePath) + "/" + projectName;
function effectiveLevel(project) {
  const permissions=project.permissions || {};
  return Math.max(permissions.project_access?.access_level || 0, permissions.group_access?.access_level || 0);
}
const endpoint = nativeProject + "/repository";
let currentRef = params.get("ref") || "HEAD";
const currentPath = params.get("path") || "";

function node(tag, text, parent) {
  const el = document.createElement(tag);
  el.textContent = text;
  if (parent) parent.append(el);
  return el;
}
function link(parent, text, href) {
  const el = node("a", text, parent);
  el.href = href;
  return el;
}
function notice(text) {
  byId("notice").hidden = !text;
  byId("notice").textContent = text;
}
function requestApi(url, options) {
  return fetch(new URL(url, location.origin), options);
}
async function json(url, options = {}) {
  const response = await requestApi(url, {cache:"no-store", ...options});
  if (!response.ok) throw new Error("HTTP " + response.status + " · " + (await response.text()).slice(0, 160));
  return response.json();
}
function run(fn) {
  Promise.resolve().then(fn).catch(err => notice(err.message));
}
function viewUrl(path, file = false, ref = currentRef) {
  const category = ref.startsWith("refs/tags/") ? "tags" : ref.startsWith("refs/heads/") ? "heads" : null;
  const revision = category ? ref.slice(("refs/"+category+"/").length) : ref;
  const tail = [revision, ...(path ? [path] : [])].join("/").split("/").map(encodeURIComponent).join("/");
  return projectPath + "/-/" + (file ? "blob/" : "tree/") + tail + (category ? "?ref_type="+category : "");
}
function apiUrl(view, path = "") {
  return endpoint + "/" + view + "?" + new URLSearchParams({ref:currentRef, path});
}
async function index() {
  byId("projects").hidden = false;
  byId("new").onclick = () => {
    byId("create").hidden = !byId("create").hidden;
    if (!byId("create").hidden) byId("create").elements.name.focus();
  };
  byId("create").onsubmit = event => {
    event.preventDefault();
    run(async () => {
      const project = await json("/api/projects", {method:"POST", headers:{"Content-Type":"application/json"},
        body:JSON.stringify({name:event.target.elements.name.value})});
      location.href = "/" + project.owner + "/" + project.name;
    });
  };
  const scope = params.get("namespace");
  let list = await json("/api/projects");
  if (scope) {
    const ns = await json("/api/v4/namespaces/"+encodeURIComponent(scope));
    if (ns.kind==="group") {location.replace(ns.web_url);return;}
    list = list.filter(p=>p.owner===ns.full_path);
    byId("projects").querySelector("h1").textContent = "Проекты · "+ns.name;
  } else {
    byId("group-index").hidden=false;
    groupForm(byId("new-group"),byId("group-create"));
    const groups=byId("groups-list");
    await issuePages("/api/v4/groups",groups,byId("more-groups"),(g,row)=>link(row,g.full_name,g.web_url));
    if (!groups.children.length) node("li","Доступных групп пока нет.",groups);
  }
  if (!list.length) node("li", "Пока нет доступных проектов.", byId("list"));
  for (const p of list) link(node("li", "", byId("list")), p.owner + " / " + p.name, "/" + p.owner + "/" + p.name);
}
function toggleForm(button, form) {
  button.hidden=false;
  button.onclick=()=>{form.hidden=!form.hidden; if (!form.hidden) form.querySelector("input").focus();};
}
function groupForm(button,form,parent) {
  toggleForm(button,form);
  form.onsubmit=e=>{
    e.preventDefault();
    run(async()=>{
      const data={name:form.elements.name.value,path:form.elements.path.value,visibility:"private"};
      if (parent) data.parent_id=parent.id;
      const g=await (await sendJson("/api/v4/groups",data)).json();
      location.href=g.web_url;
    });
  };
}
async function groupPage(existing) {
  const group=existing || await json("/api/v4/groups/"+encodeURIComponent(params.get("group")));
  const url="/api/v4/groups/"+group.id;
  document.title=group.full_name+" · GitCrab";
  byId("group-view").hidden=false;
  byId("group-name").textContent=group.full_name;
  const parent=byId("group-parent");
  parent.textContent=group.full_path;
  if (group.parent_id) {
    const parentPath=group.full_path.split("/").slice(0,-1).join("/");
    const response=await requestApi("/api/v4/groups/"+group.parent_id);
    if (response.ok) {
      parent.replaceChildren();link(parent,parentPath,(await response.json()).web_url);parent.append(" / "+group.path);
    }
  }
  const canManage=group.access_level===50;
  if (group.description) node("p",group.description,parent);
  if (canManage) {
    link(parent,"General settings",group.web_url+"/-/edit");
    byId("group-creation-policy").hidden=false;
    const form=byId("group-creation-levels");
    form.elements.projects.value=group.project_creation_level;
    form.elements.subgroups.value=group.subgroup_creation_level;
    form.onsubmit=e=>{e.preventDefault();run(async()=>{
      await sendJson(url,{project_creation_level:form.elements.projects.value,subgroup_creation_level:form.elements.subgroups.value},"PUT");
      location.reload();
    });};
  }
  const minimum={noone:51,owner:50,maintainer:40,developer:30};
  if (group.access_level>=minimum[group.subgroup_creation_level]) {
    groupForm(byId("new-subgroup"),byId("subgroup-create"),group);
  }
  if (group.access_level>=minimum[group.project_creation_level]) {
    const form=byId("group-project-create");
    toggleForm(byId("new-group-project"),form);
    form.onsubmit=e=>{e.preventDefault();run(async()=>{
      const p=await (await sendJson("/api/v4/projects",{namespace_id:group.id,name:form.elements.name.value,
        path:form.elements.path.value,initialize_with_readme:form.elements.readme.checked})).json();
      location.href=p.web_url;
    });};
  }
  async function section(path,id,more,empty,render) {
    const list=byId(id);await issuePages(url+path,list,byId(more),render);
    if (!list.children.length) node("li",empty,list);
  }
  const roles={20:"Чтение",30:"Запись",40:"Сопровождение",50:"Владелец"};
  async function roster(){
    // Allow changes only to direct grants. Read-only members can see the effective roster.
    await section("/members/all","group-members","more-group-members","Участников пока нет.",(m,row)=>{
      node("span",m.username+" · "+roles[m.access_level],row);
      if (m.expires_at) node("small","До "+m.expires_at+" (UTC)",row);
      if (canManage) {
        action(row,"Изменить доступ",async()=>{
          const response=await requestApi(url+"/members/"+m.id);
          if (response.status===404) {notice("Право унаследовано от родительской группы.");return;}
          if (!response.ok) throw new Error("HTTP "+response.status);
          if (row.querySelector("form")) return;
          const direct=await response.json();
          const edit=node("form","",row);
          const select=node("select","",node("label","Прямая роль",edit));
          for (const [value,name] of Object.entries(roles)) node("option",name,select).value=value;
          select.value=direct.access_level;
          const expiry=node("input","",node("label","Доступ до (UTC)",edit));
          expiry.type="date";expiry.value=direct.expires_at || "";
          node("button","Сохранить роль",edit);
          edit.onsubmit=e=>{e.preventDefault();run(async()=>{
            await sendJson(url+"/members/"+m.id,{access_level:Number(select.value),expires_at:expiry.value || null},"PUT");await roster();
          });};
          action(edit,"Удалить из группы",async()=>{await sendJson(url+"/members/"+m.id,undefined,"DELETE");await roster();});
        });
      }
    });
  }
  await Promise.all([
    section("/subgroups","subgroup-list","more-subgroups","Подгрупп пока нет.",(g,row)=>link(row,g.name,g.web_url)),
    section("/projects","group-projects","more-group-projects","Проектов пока нет.",(p,row)=>link(row,p.name,p.web_url)),
    roster()
  ]);
  if (canManage) {
    const form=byId("add-group-member");form.hidden=false;
    form.onsubmit=e=>{e.preventDefault();run(async()=>{
      await sendJson(url+"/members",{username:form.elements.username.value,access_level:Number(form.elements.level.value),expires_at:form.elements.expires_at.value || null});
      form.reset();await roster();
    });};
  }
}
function lineAuthors(fileApi,sha,source) {
  const toggle=byId("show-blame"),view=byId("blame-view"),more=byId("blame-more");
  const total=source.split("\n").length-(source.endsWith("\n")?1:0);
  let next=1;
  async function load() {
    const end=Math.min(next+99,total);
    const query=new URLSearchParams({ref:sha,"range[start]":next,"range[end]":end});
    more.disabled=true;
    try {
      const groups=await json(fileApi+"/blame?"+query);
      for (const group of groups) {
        const first=next;
        next+=group.lines.length;
        const row=node("li","",byId("blame-groups"));
        node("strong",first===next-1?"Строка "+first:"Строки "+first+"–"+(next-1),row);
        node("small",group.commit.author_name+" · "+group.commit.authored_date.slice(0,10),row);
        link(row,group.commit.id.slice(0,8),viewUrl(currentPath,true,group.commit.id));
        node("pre",group.lines.join("\n"),row);
      }
      more.hidden=next>total || !groups.length;
    } finally {more.disabled=false;}
  }
  toggle.hidden=false;
  toggle.onclick=()=>run(async()=>{
    toggle.disabled=true;
    try {
      if (view.hidden && next===1) await load();
      view.hidden=!view.hidden;
      byId("source").hidden=!view.hidden;
      toggle.textContent=view.hidden?repoText("Blame","Авторы строк"):repoText("Code","Показать файл");
      toggle.setAttribute("aria-expanded",String(!view.hidden));
    } finally {toggle.disabled=false;}
  });
  more.onclick=()=>run(load);
}
async function repositoryHistory() {
  const commits = await json(apiUrl("commits", currentPath));
  if (!commits.length) node("li", "История пуста.", byId("history"));
  for (const commit of commits) {
    const row = node("li", "", byId("history"));
    link(row, commit.title || "Без названия", projectPath + "/-/commit/" + commit.id);
    node("small", commit.id.slice(0, 8) + " · " + commit.author + " · " + commit.date.slice(0,10), row);
    const verify=node("button","Проверить подпись",row);
    verify.type="button";
    const status=node("small","",row);
    status.setAttribute("aria-live","polite");
    verify.onclick=()=>run(async()=>{
      verify.disabled=true;
      try {
        const response=await requestApi(projectApi+"/repository/commits/"+encodeURIComponent(commit.id)+"/signature");
        if (response.status===404) status.textContent="Подпись не найдена.";
        else if (response.status===501) status.textContent="Проверка этого типа подписи пока недоступна.";
        else {
          if (!response.ok) throw new Error("HTTP "+response.status);
          const result=await response.json();
          const messages={verified:"SSH-подпись подтверждена",unverified:"SSH-подпись недействительна",
            unknown_key:"Ключ для подписи не зарегистрирован",other_user:"Email коммитера не совпадает с владельцем ключа"};
          status.textContent=messages[result.verification_status]+(result.key?" · "+result.key.title:"");
        }
        verify.hidden=true;
      } finally {verify.disabled=false;}
    });
  }
}
function loadGitLabUI(entry) {
  const href = "/assets/gitlab-ui/style.css";
  if (!document.querySelector(`link[href="${href}"]`)) {
    const style = document.createElement("link");
    style.rel = "stylesheet";
    style.href = href;
    document.head.append(style);
  }
  return import(`/assets/gitlab-ui/${entry}.js`);
}
function gitLabArchiveLinks(projectApi, reference) {
  return ["zip","tar.gz","tar.bz2","tar"].map(format => ({
    text: format,
    path: `${projectApi}/repository/archive.${format}?${new URLSearchParams({sha:reference})}`,
  }));
}

function projectTitle(project, page) {
  return [page, project.name_with_namespace, document.documentElement.dataset.brandName || "GitCrab"].filter(Boolean).join(" · ");
}
async function projectOverview() {
  const info = await window.projectMetadata || await json(projectApi);
  document.title = projectTitle(info);
  byId("project-name").textContent = info.name;
  byId("project-name").parentElement.hidden = false;
  byId("code-view").hidden = true;
  const description = byId("project-overview-description");
  description.textContent = info.description || "";
  description.hidden = !info.description;
  byId("project-overview-work-items").href = projectPath + "/-/work_items";
  await repoHeaderActions(info);
  byId("project-overview").hidden = false;
  byId("project").hidden = false;
  if (info.issues_enabled === false) {
    byId("project-overview-work-items").hidden = true;
    return;
  }
  const list = byId("project-overview-issues");
  await issuePages(issuesApi, list, byId("project-overview-more"), (issue, row) => {
    link(row, issue.title, projectPath + "/-/work_items/" + encodeURIComponent(issue.iid));
  });
  byId("project-overview-empty").hidden = Boolean(list.children.length);
}

async function project() {
  if (repositoryLocation.has("project-metadata")) {
    await projectOverview();
    return;
  }
  byId("project").hidden = false;
  const info = await window.projectMetadata || await json(projectApi + (projectPath && !params.size ? "?statistics=true" : ""));
  document.title = projectTitle(info, forkPath ? (forkNew ? "Fork project" : "Forks") : "");
  document.addEventListener("shell:new-work-item", event => {
    if (info.archived || info.marked_for_deletion_on) return;
    event.preventDefault();
    run(() => createWorkItemPage(info,true));
  });
  if (info.marked_for_deletion_on || info.archived) {
    const state = byId("project-state");
    state.textContent = info.marked_for_deletion_on
      ? "Проект помечен на удаление. Доступно только чтение."
      : "Проект в архиве. Доступно только чтение.";
    state.hidden = false;
  }
  if (info.forked_from_project) {
    const parent = byId("fork-parent");
    parent.hidden = Boolean(separator >= 0 || params.size);
    parent.textContent = "Форк проекта ";
    link(parent, info.forked_from_project.path_with_namespace, info.forked_from_project.web_url);
    const compare = byId("compare-parent");
    compare.hidden = false;
    compare.href = projectPath + "?" + new URLSearchParams({
      view:"compare", from:"HEAD", to:currentRef, from_project_id:info.forked_from_project.id
    });
  }
  const form = byId("fork-form");
  form.elements.path.value = info.path;
  if (forkNew) form.hidden = false;
  form.onsubmit = event => {
    event.preventDefault();
    run(async () => {
      const submit = form.querySelector("button[type=submit]");
      submit.disabled = true;
      try {
        const input = {path: form.elements.path.value};
        if (form.elements.namespace.value) input.namespace_path = form.elements.namespace.value;
        if (form.elements.branch.value) input.branches = form.elements.branch.value;
        const result = await (await sendJson(projectApi + "/fork", input)).json();
        location.href = result.web_url;
      } finally { submit.disabled = false; }
    });
  };
  const issueId = params.get("issue");
  const showCommit = params.get("view") === "commit";
  const showLabels = params.get("view") === "labels";
  const milestoneId=params.get("milestone");
  const showMilestones=params.get("view")==="milestones" || milestoneId;
  const showIssues = ["issues","issue-new"].includes(params.get("view")) || showLabels || showMilestones || issueId;
  const releaseTag = params.get("release");
  const showReleases = params.get("view") === "releases" || Boolean(releaseTag);
  const showReviews = params.get("view") === "reviews";
  const showComparison = params.get("view") === "compare";
  const showSettings = params.get("view") === "settings";
  const showForks = params.get("view") === "forks";
  const reviewId = params.get("review");
  const showCI=params.get("view")==="pipelines" || params.has("pipeline") || params.has("job");
  info.wikiLinks = await window.projectWikiLinks;
  if (params.has("wiki") || ["wiki", "wiki-pages"].includes(params.get("view"))) {
    await wikiView(info, projectApi);
    return;
  }
  if (params.get("view")==="packages" || params.has("package")) {
    byId("code-view").hidden=true;
    byId("packages-view").hidden=false;
    const list=byId("packages-list"), more=byId("packages-more"), summary=byId("packages-summary");
    const packages=projectApi+"/packages", packageId=params.get("package");
    if (packageId) {
      const path=packages+"/"+encodeURIComponent(packageId);
      const pkg=await json(path);
      byId("packages-heading").textContent=pkg.name+" · "+pkg.version;
      node("span",pkg.package_type+" · "+new Date(pkg.created_at).toLocaleDateString(),summary);
      if (pkg.pipeline) link(summary," · Pipeline #"+pkg.pipeline.iid,pkg.pipeline.web_url);
      await issuePages(path+"/package_files",list,more,(file,row)=>{
        const download=link(row,decodeURIComponent(file.file_name),path+"/package_files/"+file.id+"/download");
        download.setAttribute("download","");
        node("span",file.size+" байт · SHA-256 "+file.file_sha256,row);
      });
      if (!list.children.length) node("li","Файлов пока нет.",list);
    } else {
      await issuePages(packages+"?order_by=created_at&sort=desc",list,more,(pkg,row)=>{
        if (pkg._links.web_path) {
          const item=link(row,pkg.name,pkg._links.web_path);
          item.dataset.testid="details-link";
        } else {
          node("span",pkg.name,row);
        }
        node("span",pkg.version+" · "+pkg.package_type,row);
      });
      if (!list.children.length) node("li","В проекте пока нет пакетов.",list);
    }
    return;
  }
  if (showCI) {
    byId("code-view").hidden=true;
    byId("ci-view").hidden=false;
    const api=projectApi+"/pipelines";
    const id=params.get("pipeline");
    const writerLevel=effectiveLevel(info);
    const canCreate=writerLevel>=30 && !info.archived && !info.marked_for_deletion_on;
    const webApi="/api/ui/projects/"+info.id+"/pipelines";
    if (id==="new") {
      const mrIid=params.get("merge_request_iid");
      const [{mountPipelineForm},options,mergeRequest]=await Promise.all([
        loadGitLabUI("pipeline-new"),json(webApi),
        /^\d+$/.test(mrIid || "") ? json(projectApi+"/merge_requests/"+mrIid) : null,
      ]);
      const relatedMergeRequest = mergeRequest ? {
        webPath:`${projectPath}/-/merge_requests/${mergeRequest.iid}`,
      } : null;
      byId("ci-heading").hidden=true;
      byId("ci-summary").hidden=true;
      byId("ci-list").hidden=true;
      byId("ci-pipeline-form").hidden=false;
      mountPipelineForm(byId("js-new-pipeline"), {
        defaultBranch:info.default_branch || "", projectId:info.id, projectPath,
        projectRole:writerLevel>=40 ? "maintainer" : "developer",
        ref:mergeRequest?.source_branch || params.get("ref"),
        canSetVariables:options.can_set_variables, relatedMergeRequest,
        getVariablePrefill: (ref, signal) => json("/api/ui/projects/"+info.id+"/pipeline-prefill?"+
          new URLSearchParams({ref}), {signal}),
        createPipeline: async data => {
          if (mergeRequest) {
            const result = await json("/api/graphql", {
              method:"POST", headers:{"Content-Type":"application/json"}, body:JSON.stringify({
                query:`mutation RunMergeRequestPipeline($input: PipelineCreateInput!) {
                  pipelineCreate(input: $input) { pipeline { path } errors }
                }`,
                variables:{input:{
                  projectPath:info.path_with_namespace,
                  mergeRequestIid:String(mergeRequest.iid),
                  ref:data.ref,
                  variables:data.variables.map(({key,value,variable_type})=>({key,value,variableType:variable_type.toUpperCase()})),
                  inputs:data.inputs,
                }},
              }),
            });
            const created = result.data?.pipelineCreate;
            if (!created?.pipeline?.path) {
              throw new Error(created?.errors?.[0] || result.errors?.[0]?.message || "Pipeline could not be created");
            }
            return {web_url:created.pipeline.path};
          }
          const response=await requestApi(webApi,{method:"POST",headers:{"Content-Type":"application/json"},body:JSON.stringify(data)});
          if (!response.ok) {
            const content=await response.text();
            let message=content;
            try { message=JSON.parse(content).message || content; } catch {}
            throw new Error(message || "HTTP "+response.status);
          }
          return response.json();
        },
      });
      return;
    }
    if (!id && !params.has("job")) {
      const account = repositoryLocation.has("guest") ? {} : await json("/api/account");
      document.title = projectTitle(info, repoText("Pipelines", "Конвейеры"));
      byId("ci-heading").hidden=true;
      byId("ci-summary").hidden=true;
      byId("ci-list").hidden=true;
      byId("pipelines-list-vue").hidden=false;
      const {mountPipelineList}=await loadGitLabUI("pipeline-list");
      await mountPipelineList(byId("pipelines-list-vue"), {
        projectId:info.id, projectPath, defaultBranch:info.default_branch,
        canCreate, username:account.username,
      });
      return;
    }
    const {mountStatus, mountPipelineStages} = await loadGitLabUI("ci");
    const list=byId("ci-list"), more=byId("ci-more");
    if (params.has("job")) {
      const path=projectApi+"/jobs/"+encodeURIComponent(params.get("job"));
      const job=await json(path);
      byId("ci-heading").textContent=job.name;
      const summary=byId("ci-summary");
      link(summary,"Pipeline #"+job.pipeline.iid,job.pipeline.web_url).dataset.testid="pipeline-path";
      node("span"," · "+job.stage+" · ",summary);
      mountStatus(node("span","",summary),job.status);
      if (job.status === "manual" && effectiveLevel(info) >= 30) {
        action(summary,"Запустить задание",async () => {
          await sendJson(path + "/play", {});
          location.reload();
        });
      }
      if (job.artifacts_file) {
        const download=link(summary,"Скачать "+job.artifacts_file.filename,path+"/artifacts");
        download.setAttribute("download",job.artifacts_file.filename);
      }
      const response=await requestApi(path+"/trace",{cache:"no-store"});
      if (!response.ok) throw new Error("HTTP "+response.status);
      const log=byId("ci-log");
      const content=await response.text();
      log.textContent=content.replace(/\x1b\[[0-9;]*[A-Za-z]/g,"") || "Журнал пока пуст.";
      log.hidden=false;
      if (["created","pending","running","preparing","waiting_for_resource"].includes(job.status)) {
        const refresh=async()=>{
          if(document.visibilityState==="visible"){
            try {
              const next=await json(path);
              if(next.status!==job.status){location.reload();return;}
              if(next.status==="running"){
                const trace=await requestApi(path+"/trace",{cache:"no-store"});
                if(trace.ok) log.textContent=(await trace.text()).replace(/\x1b\[[0-9;]*[A-Za-z]/g,"") || "Журнал пока пуст.";
              }
            } catch { return; }
          }
          window.setTimeout(refresh,3000);
        };
        window.setTimeout(refresh,3000);
      }
    } else {
      const pipe=await json(api+"/"+encodeURIComponent(id));
      byId("ci-heading").textContent="Pipeline #"+pipe.iid;
      byId("ci-heading").dataset.testid="pipeline-header";
      const summary=byId("ci-summary");
      summary.textContent=[pipe.ref,pipe.sha.slice(0,8),pipe.config_error].filter(Boolean).join(" · ")+" · ";
      const status = node("span","",summary);
      mountStatus(status,pipe.status);
      const stages = node("div","",summary);
      stages.dataset.testid = "pipeline-stage-summary";
      const loadJobs = () => issuePages(api+"/"+encodeURIComponent(id)+"/jobs",list,more,(job,row)=>{
        row.dataset.testid="ci-job-item";
        link(row,job.name,job.web_url);
        node("span",job.stage,row);
        mountStatus(node("span","",row),job.status);
      });
      await Promise.all([loadJobs(), mountPipelineStages(stages, {
        projectPath,
        load: () => json("/api/ui/projects/"+info.id+"/pipelines/"+encodeURIComponent(id)+"/stages"),
        runAction: (jobId, action) => sendJson(projectApi+"/jobs/"+encodeURIComponent(jobId)+"/"+action, {}),
        onRefresh: state => {status.replaceChildren();mountStatus(status,state);return loadJobs();},
        onError: error => notice(error.message),
      })]);
    }
    return;
  }
  byId("code-view").hidden = Boolean(showCommit || showReleases || showIssues || reviewId || showReviews || showSettings || showComparison || showForks);
  if (showCommit) await showCommitDetail(params.get("sha"), info);
  else if (releaseTag) await releaseDetail(info,releaseTag);
  else if (showReleases) await releaseList(info);
  else if (issueId) await renderIssue(issueId);
  else if (showMilestones) await milestones(milestoneId);
  else if (showLabels) await labelList();
  else if (params.get("view") === "issue-new") await createWorkItemPage(info);
  else if (showIssues) await issueList(info);
  else if (reviewId && mergeRequestPath && pathParts[separator+3]==="edit") await mrEditPage(info,reviewId);
  else if (reviewId) await renderReview(reviewId);
  else if (showReviews && mergeRequestPath && pathParts[separator + 2] === "new") await mrNewPage(info);
  else if (showReviews && mergeRequestPath) await mrPageList(info);
  else if (showReviews) await reviewList(info);
  else if (showSettings) await settings(info);
  else if (showForks && !forkNew) await forkList(info);
  else if (forkNew) form.elements.path.focus();
  else if (showComparison) await compareView();
  else await repositoryView(info);
}
function releaseDate(release) {
  return new Date(release.released_at).toLocaleString("ru-RU") + (release.upcoming_release ? " · Предстоящий релиз" : "");
}
async function releaseMilestones(form,existing) {
  const select=form.elements.milestone_ids,more=form.elements.more_milestones;
  const seen=new Set();
  function add(milestone,selected) {
    if (seen.has(milestone.id)) return;
    seen.add(milestone.id);
    select.add(new Option(milestone.title,milestone.id,selected,selected));
  }
  for (const m of existing) add(m,true);
  let next="1";
  async function fetchPage() {
    more.disabled=true;
    try {
      const response=await requestApi(projectApi+"/milestones?"+new URLSearchParams({per_page:25,page:next}));
      if (!response.ok) throw new Error("HTTP "+response.status);
      for (const m of await response.json()) add(m,false);
      next=response.headers.get("x-next-page");
      more.hidden=!next;
    } finally {more.disabled=false;}
  }
  more.onclick=()=>run(fetchPage);
  await fetchPage();
}
function releaseFields(form) {
  const data=Object.fromEntries(new FormData(form));
  data.milestone_ids=Array.from(form.elements.milestone_ids.selectedOptions,option=>Number(option.value));
  return data;
}
function releaseCancelUrl(fallback) {
  const back = new URLSearchParams(location.search).get("back_url");
  if (back) {
    try {
      const target = new URL(back,location.origin);
      if (target.origin === location.origin) return target.href;
    } catch {}
  }
  return fallback;
}
function releaseAssets(release,url,writable) {
  const list=byId("release-assets"),editor=byId("release-asset-editor"),form=byId("asset-form");
  editor.hidden=!writable;
  list.hidden=!release.assets.links.length;
  let selected=null;
  function edit(asset) {
    selected=asset;
    form.reset();
    if (asset) {
      for (const key of ["name","url","link_type","direct_asset_path"]) form.elements[key].value=asset[key] || "";
      editor.open=true;
    }
    form.elements.submit_asset.textContent=asset?"Сохранить ссылку":"Добавить ссылку";
    form.elements.cancel_asset.hidden=!asset;
  }
  for (const asset of release.assets.links) {
    const row=node("li","",list);
    const a=link(row,asset.name,asset.direct_asset_url);
    a.rel="noreferrer";
    if (!writable) continue;
    const change=node("button","Изменить",row);
    change.onclick=()=>edit(asset);
    const drop=node("details","",row);
    node("summary","Удалить ссылку",drop);
    node("button","Подтвердить удаление",drop).onclick=()=>run(async()=>{
      await sendJson(url+"/assets/links/"+asset.id,undefined,"DELETE");location.reload();
    });
  }
  form.elements.cancel_asset.onclick=()=>edit(null);
  form.onsubmit=event=>{
    event.preventDefault();run(async()=>{
      const data=Object.fromEntries(new FormData(form));
      data.direct_asset_path=data.direct_asset_path||null;
      const path=url+"/assets/links"+(selected?"/"+selected.id:"");
      await sendJson(path,data,selected?"PUT":"POST");location.reload();
    });
  };
}
async function releaseList(project) {
  document.title = projectTitle(project,releaseNew ? repoText("New release","Новый релиз") : repoText("Releases","Релизы"));
  byId("releases-view").hidden = false;
  const path = projectPath + "/-/releases";
  if (!releaseNew) {
    const list = byId("release-list");
    await issuePages(projectApi + "/releases", list, byId("more-releases"), (release,row) => {
      node("a","",row).name = release.tag_name;
      link(row,release.name,release._links.self);
      node("small", release.tag_name + " · " + releaseDate(release),row);
    });
    byId("releases-empty").hidden = Boolean(list.children.length);
  }
  if (effectiveLevel(project) < 30 || project.archived || project.marked_for_deletion_on) return;
  if (releasePath && !releaseNew) {
    const action = byId("release-new-link");
    action.href = path + "/new";
    action.hidden = false;
    return;
  }
  const panel = byId("release-create");
  panel.hidden = false;
  const form = byId("release-create-form");
  if (releaseNew) {
    panel.open = true;
    byId("release-list-heading").textContent = "Создать релиз";
    form.elements.tag_name.value = new URLSearchParams(location.search).get("tag_name") || "";
    const cancel = byId("release-create-cancel");
    cancel.href = releaseCancelUrl(path);
    cancel.hidden = false;
  }
  await releaseMilestones(form,[]);
  form.onsubmit = event => {
    event.preventDefault();
    run(async () => {
      const data = releaseFields(form);
      if (!data.name) delete data.name;
      if (!data.ref) delete data.ref;
      const release = await (await sendJson(projectApi+"/releases",data)).json();
      location.href = release._links.self;
    });
  };
}
async function releaseDetail(project,tag) {
  const url = projectApi + "/releases/" + encodeURIComponent(tag);
  const release = await json(url);
  byId("release-view").hidden = false;
  byId("release-title").textContent = release.name;
  document.title = projectTitle(project,release.name);
  const meta = byId("release-meta");
  meta.textContent = release.tag_name+" · ";
  if (release.author) link(meta, release.author.username, release.author.web_url);
  else meta.append("Автор не указан");
  meta.append(" · "+releaseDate(release));
  link(byId("release-commit"), "Коммит " + release.commit.short_id, viewUrl("",false,release.commit.id));
  byId("release-description").textContent = release.description;
  for (const source of release.assets.sources) link(byId("release-downloads"),"Скачать " + source.format,source.url);
  const milestones=release.milestones||[];
  byId("release-milestones").hidden=!milestones.length;
  for (const m of milestones) link(node("li","",byId("release-milestones")),m.title,m.web_url);
  const writable = releasePath ? repositoryLocation.has("release-editable") : effectiveLevel(project) >= 30;
  releaseAssets(release,url,writable);
  if (!writable) return;
  byId("release-delete").hidden = false;
  byId("delete-release-confirm").onclick = () => run(async () => {
    await sendJson(url,undefined,"DELETE");
    location.href = projectPath + "/-/releases";
  });
  if (releasePath && !releaseEdit) {
    const action = byId("release-edit-link");
    action.href = release._links.self + "/edit";
    action.hidden = false;
    return;
  }
  const panel = byId("release-edit");
  panel.hidden = false;
  if (releaseEdit) {
    panel.open = true;
    const cancel = byId("release-edit-cancel");
    cancel.href = releaseCancelUrl(projectPath + "/-/releases#" + encodeURIComponent(tag).replaceAll("%2F","/"));
    cancel.hidden = false;
  }
  const form = byId("release-edit-form");
  await releaseMilestones(form,milestones);
  form.elements.name.value = release.name;
  form.elements.description.value = release.description;
  form.onsubmit = event => {
    event.preventDefault();
    run(async () => {
      await sendJson(url,releaseFields(form),"PUT");
      if (releaseEdit) location.href = release._links.self;
      else location.reload();
    });
  };
}
async function forkList(project) {
  byId("forks-view").hidden = false;
  if (!repositoryLocation.has("guest")) link(byId("shell-breadcrumb-actions"), repoText("Fork","Создать форк"), projectPath + "/-/forks/new");
  const list = byId("forks-list");
  await issuePages(projectApi + "/forks", list, byId("more-forks"),
    (fork, row) => link(row, fork.path_with_namespace, fork.web_url));
  byId("forks-empty").hidden = list.children.length > 0;
  if (effectiveLevel(project) === 50 && (project.forked_from_project || project.forks_count)) {
    byId("unlink-fork").hidden = false;
    byId("unlink-confirm").onclick = () => run(async () => {
      await sendJson(projectApi + "/fork", undefined, "DELETE");
      location.reload();
    });
  }
}

async function compareSuggestions() {
  const refs=await json(endpoint+"/refs");
  for (const ref of refs) {
    const opt=document.createElement("option");
    opt.value=ref;
    byId("compare-refs").append(opt);
  }
}
async function compareView() {
  const form=byId("compare-form");
  const base=params.get("from"),head=params.get("to"),fromProject=params.get("from_project_id");
  form.elements.from_project_id.value=fromProject || "";
  if (fromProject) form.elements.from.removeAttribute("list");
  form.elements.from.value=base || "HEAD";
  form.elements.to.value=head || "";
  form.elements.straight.checked=params.get("straight")==="true";
  byId("compare-view").hidden=false;
  compareSuggestions().catch(() => {
    byId("compare-refs-note").hidden=false;
  });
  if (!base || !head) return;
  const query=new URLSearchParams({from:base,to:head,straight:String(form.elements.straight.checked),unidiff:"true"});
  if (fromProject) query.set("from_project_id",fromProject);
  const result=await json(projectApi+"/repository/compare?"+query);
  byId("compare-summary").textContent=result.compare_same_ref?"Обе версии указывают на один коммит.":
    "Коммитов: "+result.commits.length+" · Файлов в сравнении: "+result.diffs.length+(result.compare_timeout?" · Достигнут предел размера, показана часть сравнения.":"");
  byId("compare-history").hidden=!result.commits.length;
  for (const commit of result.commits) node("li",commit.short_id+" · "+commit.title,byId("compare-commits"));
  for (const file of result.diffs) {
    const box=node("details","",byId("compare-files"));
    node("summary",file.renamed_file?file.old_path+" → "+file.new_path:file.new_path,box);
    box.ontoggle=()=>{
      if (box.open && !box.querySelector("pre")) node("pre",file.diff,box).className="patch";
    };
  }
}

const reviewsApi = nativeProject + "/reviews";
async function sendJson(url, data, method = "POST") {
  const response = await requestApi(url, {method, headers:{"Content-Type":"application/json"},body:JSON.stringify(data)});
  if (!response.ok) throw new Error("HTTP " + response.status + " · " + (await response.text()).slice(0,160));
  return response;
}
function squashControl(input, policy, preference) {
  input.disabled=policy==="always" || policy==="never";
  input.checked=policy==="always" || (policy!=="never" && preference);
}
async function reviewList(project) {
  byId("reviews-view").hidden = false;
  const filter = byId("review-filter");
  filter.elements.labels.value = params.get("labels") || "";
  filter.elements.state.value = params.get("state") || "all";
  await choices(filter.elements.assignee_id,projectApi+"/members/all","username",null);
  async function search() {
    const list = byId("review-list");
    const status = {opened:"Открыт",closed:"Закрыт",merged:"Слит"};
    const query=new URLSearchParams(new FormData(filter));
    if (!query.get("draft")) query.delete("draft");
    await issuePages(projectApi+"/merge_requests?"+query,list,byId("more-reviews"),(mr,row)=>{
      link(row,"!"+mr.iid+" "+mr.title,mr.web_url);
      node("small",status[mr.state]+" · "+mr.source_branch+" → "+mr.target_branch,row);
      itemMetadata(mr,row,"reviews");
    });
    if (!list.children.length) node("li","Запросов пока нет.",list);
  }
  filter.onsubmit = e=>{e.preventDefault();run(search);};
  await search();
  if (!await writableProject()) return;
  const branches = (await json(endpoint + "/refs")).filter(r => r.startsWith("refs/heads/")).map(r => r.slice(11));
  const parent=project.forked_from_project;
  if (!branches.length || (branches.length < 2 && !parent)) return;
  const form=byId("draft-review");
  const destination=form.elements.target_project_id;
  destination.add(new Option(project.path_with_namespace,project.id));
  if (parent) {
    destination.add(new Option(parent.path_with_namespace,parent.id));
    destination.closest("label").hidden=false;
  }
  for (const name of branches) form.elements.source.add(new Option(name,name));
  destination.value=String(branches.length===1 && parent ? parent.id : project.id);
  async function targetChanged() {
    const selected=destination.value;
    const foreign=Number(selected)!==project.id;
    const target=foreign ? await json("/api/v4/projects/"+selected) : project;
    const targetRefs=foreign ? (await json("/api/projects/"+encodeURIComponent(target.namespace.full_path)+"/"+target.path+"/repository/refs"))
      .filter(r=>r.startsWith("refs/heads/")).map(r=>r.slice(11)) : branches;
    if (destination.value!==selected) return;
    form.elements.target.replaceChildren(...targetRefs.map(n=>new Option(n,n)));
    form.elements.target.value=targetRefs.includes(target.default_branch) ? target.default_branch : targetRefs[0] || "";
    if (!foreign) form.elements.source.value=branches.find(n=>n!==form.elements.target.value) || branches[0];
    squashControl(form.elements.squash,target.squash_option,target.squash_option==="default_on");
    form.elements.remove_source_branch.disabled=foreign;
    form.elements.remove_source_branch.closest("label").hidden=foreign;
    if (foreign) form.elements.remove_source_branch.checked=false;
    if (effectiveLevel(target)>=30) await metadataForm(form,null,"/api/v4/projects/"+selected);
    else for (const name of ["labels","assignee_id","milestone_id"]) {
      form.elements[name].disabled=true;
      form.elements[name].closest("label").hidden=true;
    }
  }
  destination.onchange=()=>run(targetChanged);
  await targetChanged();
  form.hidden=false;
  form.onsubmit = event => {
    event.preventDefault();
    run(async () => {
      const {source,target,...data} = itemPayload(form);
      if (form.elements.draft.checked) data.draft=true;
      data.remove_source_branch=form.elements.remove_source_branch.checked;
      data.squash=form.elements.squash.checked;
      const response = await sendJson(projectApi+"/merge_requests",{...data,target_project_id:Number(destination.value),source_branch:source,target_branch:target});
      location.href = (await response.json()).web_url;
    });
  };
}
async function renderReview(id) {
  const url = reviewsApi + "/" + encodeURIComponent(id);
  const detail = await json(url);
  byId("review-view").hidden = false;
  const numbered=projectApi+"/merge_requests/"+detail.review.iid;
  todoButton(byId("review-todo"), numbered);
  const mr=await json(numbered);
  byId("review-view").dataset.uploadProject = mr.project_id;
  if (typeof dashboard !== "undefined") dashboard.recordView?.("review",mr.project_id,mr.iid);
  itemMetadata(mr,byId("review-milestone"),"reviews");
  const project = await json(projectApi);
  document.title = projectTitle(project, mr.title + " (!" + mr.iid + ") · " + reviewText("Merge requests", "Запросы на слияние"));
  const canWrite = effectiveLevel(project)>=30;
  if (canWrite && !detail.imported_history) {
    const form=byId("review-milestone-edit");
    await metadataForm(form,mr);
    form.hidden=false;
    form.onsubmit=e=>{e.preventDefault(); run(async()=>{
      const data=itemPayload(form,mr);
      if (Object.keys(data).length) await sendJson(numbered,data,"PUT");
      location.reload();
    });};
  }
  if (detail.can_change_state && detail.state==="open") {
    const draft=byId("toggle-review-draft");
    draft.hidden=false;
    draft.textContent=mr.draft?"Готов к слиянию":"Пометить черновиком";
    draft.onclick=()=>run(async()=>{await sendJson(numbered,{draft:!mr.draft},"PUT");location.reload();});
    const edit=byId("edit-review-text"), form=byId("review-text-form");
    edit.hidden=false;
    edit.onclick=()=>{
      squashControl(form.elements.squash,project.squash_option,mr.squash);
      form.elements.title.value=mr.title;
      form.elements.description.value=mr.description;
      form.hidden=false;
      edit.hidden=true;
      form.elements.title.focus();
    };
    byId("cancel-review-text").onclick=()=>{form.hidden=true;edit.hidden=false;};
    form.onsubmit=e=>{e.preventDefault();run(async()=>{
      const changes=itemPayload(form,mr);
      delete changes.squash;
      if (!form.elements.squash.disabled && form.elements.squash.checked!==mr.squash)
        changes.squash=form.elements.squash.checked;
      if (Object.keys(changes).length) await sendJson(numbered,changes,"PUT");
      location.reload();
    });};
  }
  byId("review-title").textContent = "!" + detail.review.iid + " " + detail.review.title;
  byId("review-description").textContent = detail.review.description;
  byId("review-status").textContent = ({merged:"Слит",open:"Открыт",closed:"Закрыт"}[detail.state]) + " · " + (mr.source_project_id!==mr.target_project_id ? "Проект #"+mr.source_project_id+" / " : "") + detail.review.source_branch + " → " + detail.review.target_branch;
  byId("patch").textContent = detail.patch === null ? "Предпросмотр изменений недоступен." : detail.patch || "Изменений в файлах нет.";
  if (detail.revisions && !detail.imported_history) {
    const sha=detail.revisions.head;
    const result=await requestApi(numbered+"/approvals?sha="+encodeURIComponent(sha));
    const box=byId("review-approvals"), label=byId("approval-status"), vote=byId("vote-approval");
    const currentViewerId=(await json("/api/v4/user")).id;
    const display=state=>{
      const names=state.approved_by.map(entry=>entry.user.username);
      label.textContent=names.length ? reviewText("Approved by ", "Одобрили: ")+names.join(", ") : reviewText("Approval is optional","Одобрений пока нет.");
      vote.hidden=detail.state!=="open" || !(state.user_can_approve || (state.user_has_approved && (canWrite || mr.author.id===currentViewerId || mr.assignee?.id===currentViewerId)));
      vote.textContent=state.user_has_approved?reviewText("Revoke approval","Отозвать одобрение"):reviewText("Approve","Одобрить изменения");
      vote.onclick=()=>run(async()=>{
        vote.disabled=true;
        try {
          const endpoint=state.user_has_approved?"/unapprove":"/approve";
          display(await (await sendJson(numbered+endpoint, {sha})).json());
        } finally { vote.disabled=false; }
      });
    };
    if (result.ok) {
      display(await result.json());
      box.hidden=false;
    } else if (result.status===409) {
      label.textContent="Исходная ветка изменилась. Обнови страницу для просмотра новой версии.";
      box.hidden=false;
    }
  }
  if (mr.has_imported_approvals) {
    const list=await json(numbered+"/imported_approvals");
    const history=node("details","",byId("review-approvals"));
    node("summary","Одобрения из выгрузки GitLab",history);
    for (const vote of list) node("p",vote.user.username+" · "+new Date(vote.approved_at).toLocaleString(),history);
    byId("review-approvals").hidden=false;
  }
  const check = byId("check-merge");
  check.hidden = detail.state !== "open";
  check.onclick = () => run(async () => {
    check.disabled = true;
    try {
      const answer = await json(url + "/mergeability");
      const messages = {
        draft:"Запрос пока в черновиках.",
        discussions_not_resolved:"Перед слиянием заверши открытые обсуждения.",
        fast_forward:"Возможно слияние fast-forward.",
        merge_commit:"Ветки разошлись. Можно создать коммит слияния.",
        conflicts:"Перед слиянием разреши конфликты в исходной ветке.",
        rebase_required:"Обнови исходную ветку относительно целевой, затем повтори слияние.",
        merge_commit_required:"Настройки проекта требуют создать коммит слияния.",
        already_integrated:"Изменения уже входят в целевую ветку.",
        unrelated:"У веток нет общего предка.",
        missing_branch:"Одна из веток удалена.",
        source_unavailable:"Исходная ветка или права автора изменились. Слияние сейчас недоступно.",
        merged:"Запрос уже слит.", closed:"Запрос закрыт."
      };
      const list = byId("merge-conflicts");
      list.replaceChildren();
      for (const path of answer.conflicts) node("li",path,list);
      list.hidden = answer.conflicts.length === 0;
      const stale = answer.revisions && detail.revisions &&
        (answer.revisions.base !== detail.revisions.base || answer.revisions.head !== detail.revisions.head);
      byId("merge-check-status").textContent = messages[answer.status] +
        (stale ? " Ветки изменились. Обнови страницу, чтобы увидеть новый diff." : "");
      if (stale) button.disabled = true;
    } finally { check.disabled = false; }
  });
  const button = byId("merge-review");
  button.hidden = !(detail.can_merge && detail.revisions && detail.patch !== null);
  byId("strategy-box").hidden = button.hidden;
  const strategy=byId("merge-strategy");
  const projectMergeCommit=project.merge_method==="merge" || project.merge_method==="rebase_merge";
  const plain=projectMergeCommit?"merge_commit":"fast_forward";
  for (const option of strategy.options) {
    option.disabled=(option.value==="squash" && project.squash_option==="never") ||
      (option.value!=="squash" && (project.squash_option==="always" || (project.merge_method && option.value!==plain)));
    if (option.value==="squash" && projectMergeCommit) option.textContent="Squash с отдельным коммитом слияния";
  }
  strategy.value=mr.squash_on_merge ? "squash" : plain;
  strategy.disabled=Array.from(strategy.options).filter(option=>!option.disabled).length===1;
  const message=byId("merge-squash-message");
  strategy.onchange=()=>{
    byId("merge-message-label").hidden=strategy.value!=="squash";
    byId("merge-commit-message-label").hidden=!(strategy.value==="merge_commit" || (strategy.value==="squash" && projectMergeCommit));
  };
  strategy.onchange();
  byId("remove-merge-source").checked=mr.force_remove_source_branch;
  byId("remove-merge-source").disabled=mr.source_project_id!==mr.target_project_id;
  byId("remove-merge-source").closest("label").hidden=mr.source_project_id!==mr.target_project_id;
  button.onclick = () => run(async () => {
    const request={...detail.revisions,strategy:strategy.value,should_remove_source_branch:byId("remove-merge-source").checked};
    if (strategy.value==="squash" && message.value.trim()) request.squash_commit_message=message.value;
    const commitMessage=byId("merge-commit-message").value;
    if (!byId("merge-commit-message-label").hidden && commitMessage.trim()) request.merge_commit_message=commitMessage;
    await sendJson(url+"/merge",request);
    location.reload();
  });
  if (detail.imported_history) byId("review-status").append(" · История из GitLab");
  if (detail.merge_sha) byId("review-status").append(" · " + detail.merge_sha.slice(0,8));
  if (detail.source_removed === true) byId("review-status").append(" · Исходная ветка удалена при слиянии.");
  if (detail.source_removed === false) byId("review-status").append(" · Правила проекта сохранили исходную ветку.");
  const edit = byId("edit-review");
  edit.hidden = !detail.can_change_state;
  edit.textContent = detail.state === "closed" ? "Открыть повторно" : "Закрыть запрос";
  edit.onclick = () => run(async () => {
    await sendJson(url,{state_event:detail.state === "closed" ? "reopen" : "close"},"PUT");
    location.reload();
  });
  const canResolve = canWrite || (await json("/api/v4/user")).id === mr.author.id;
  const ruleMessage = "Перед слиянием заверши открытые обсуждения.";
  if (detail.state === "open" && !mr.blocking_discussions_resolved) byId("merge-check-status").textContent=ruleMessage;
  async function refreshMerge() {
    if (!project.only_allow_merge_if_all_discussions_are_resolved || detail.state !== "open") return;
    const latest = await json(url);
    const current = latest.revisions && detail.revisions && latest.revisions.head === detail.revisions.head
      && latest.revisions.base === detail.revisions.base;
    button.hidden = !(latest.can_merge && current && latest.patch !== null);
    byId("strategy-box").hidden = button.hidden;
    const refreshed = await json(numbered);
    byId("merge-check-status").textContent = refreshed.blocking_discussions_resolved ? "" : ruleMessage;
  }
  const addDiscussion = await renderDiscussions(numbered+"/discussions", canResolve, refreshMerge);
  if (detail.state === "open" && mr.diff_refs && detail.patch) {
    lineComments(numbered, mr.diff_refs, addDiscussion);
  }
  if (mergeRequestPath) await mrDetailLayout(detail, mr, project);
}
async function renderDiscussions(url, canResolve, refreshMerge) {
  const list = byId("comments");
  const shown = new Map();
  function draw(thread, row) {
    row.replaceChildren();
    for (const comment of thread.notes) {
      const entry = node("div", "", row);
      node("small", comment.author.username, entry);
      if (comment.position) {
        const p = comment.position;
        const file = p.position_type === "file";
        const location = file ? p.new_path : (p.new_line ? p.new_path + ":" + p.new_line : p.old_path + ":" + p.old_line);
        node("small", location + " · " + (file || p.new_line ? p.head_sha : p.base_sha).slice(0,8), entry);
      }
      const body = node("div", comment.body, entry);
      body.className = "discussion-body mr-prose";
      if (mergeRequestPath) run(() => workProse(body, comment.body));
    }
    const path = url + "/" + encodeURIComponent(thread.id);
    row.dataset.testid = "noteable-note-container";
    row.dataset.system = String(thread.notes.every(comment => comment.system));
    const actions = node("div", "", row);
    actions.className = "discussion-actions";
    const reply = node("button", reviewText("Reply","Ответить"), actions);
    const first = thread.notes[0];
    if (first.resolvable) {
      if (first.resolved) node("small", "Обсуждение завершено" + (first.resolved_by ? " · " + first.resolved_by.username : ""), actions);
      if (canResolve) {
        const toggle = node("button", first.resolved ? "Открыть обсуждение снова" : "Завершить обсуждение", actions);
        toggle.onclick = () => run(async () => {
          toggle.disabled = true;
          try {
            draw(await (await sendJson(path, {resolved:!first.resolved}, "PUT")).json(), row);
            await refreshMerge();
          }
          finally {toggle.disabled = false;}
        });
      }
    }
    const form = node("form", "", row);
    form.hidden = true;
    const field = node("textarea", "", node("label", reviewText("Reply","Ответ"), form));
    field.maxLength = 4096;
    field.required = true;
    const submit = node("button", reviewText("Reply","Отправить ответ"), form);
    reply.onclick = () => {
      form.hidden = !form.hidden;
      if (!form.hidden) {
        if (mergeRequestPath && !field.closest(".work-editor")) mountProjectMarkdownEditor(field, reviewText("Reply","Ответ"));
        field.focus();
      }
    };
    form.onsubmit = event => {
      event.preventDefault();
      run(async () => {
        submit.disabled = true;
        try {
          await sendJson(path+"/notes", {body:field.value});
          draw(await json(path), row);
          await refreshMerge();
        } finally {submit.disabled = false;}
      });
    };
  }
  await issuePages(url, list, byId("older-comments"), (thread,row) => {
    if (shown.has(thread.id)) {row.remove(); return;}
    shown.set(thread.id,row);
    draw(thread,row);
  });
  const empty = shown.size ? null : node("li", "Комментариев пока нет.", list);
  async function add(group) {
    if (empty) empty.remove();
    const row = node("li","");
    list.prepend(row);
    shown.set(group.id,row);
    draw(group,row);
    await refreshMerge();
  }
  const form = byId("comment-form");
  const submit = form.querySelector("button");
  form.onsubmit = event => {
    event.preventDefault();
    run(async () => {
      submit.disabled = true;
      try {
        const payload = {body:form.elements.body.value};
        if (form.elements.comment_type?.value === "note") {
          await sendJson(url.replace(/\/discussions$/, "/notes"),payload);
          location.reload();
          return;
        }
        const group = await (await sendJson(url,payload)).json();
        await add(group);
        form.reset();
      } finally {submit.disabled = false;}
    });
  };
  return add;
}

function* hunkLines(patch) {
  let oldLine, newLine;
  for (const line of patch.split("\n")) {
    if (line.startsWith("@@ ")) {
      const match = /^@@ -(\d+)(?:,\d+)? \+(\d+)(?:,\d+)? @@/.exec(line);
      if (!match) { oldLine = undefined; continue; }
      oldLine = Number(match[1]);
      newLine = Number(match[2]);
    } else if (oldLine !== undefined && ["+", "-", " "].includes(line[0])) {
      const old = line[0] === "+" ? null : oldLine++;
      const next = line[0] === "-" ? null : newLine++;
      const number = next === null ? "−" + old : old === null ? "+" + next : old + " → " + next;
      yield {old_line:old, new_line:next, label:number + "  " + line.slice(1,121)};
    }
  }
}
function lineComments(url, refs, add) {
  const open = byId("start-line-note"), form = byId("line-note-form"), select = byId("diff-line");
  const prev = byId("diff-prev"), next = byId("diff-next");
  const back = byId("lines-prev"), more = byId("lines-next");
  const submit = byId("send-line-note");
  let file, page = 1, iterator, lines = [], offset = 0, done = false, loading = false;
  function showLines() {
    const size = 100;
    while (!done && lines.length <= offset + size) {
      const item = iterator.next();
      if (item.done) done = true; else lines.push(item.value);
    }
    select.replaceChildren();
    for (let i = offset; i < Math.min(lines.length, offset + size); i++) {
      node("option",lines[i].label,select).value = i;
    }
    if (!lines.length) node("option","В этом файле нет строк текстового патча",select);
    select.disabled = submit.disabled = !lines.length;
    back.hidden = offset === 0;
    more.hidden = lines.length <= offset + size;
  }
  async function showFile(number) {
    if (loading) return;
    loading = true;
    prev.disabled = next.disabled = submit.disabled = true;
    try {
      const response = await requestApi(url+"/diffs?per_page=1&page="+number,{cache:"no-store"});
      if (!response.ok) throw new Error("HTTP " + response.status);
      const files = await response.json();
      file = files[0];
      page = number;
      byId("diff-filename").textContent = file
        ? (file.renamed_file ? file.old_path + " → " : "") + file.new_path : "Изменённых файлов нет";
      iterator = hunkLines(file ? file.diff : "");
      lines = []; offset = 0; done = false;
      showLines();
      prev.hidden = page === 1;
      next.hidden = !response.headers.get("x-next-page");
    } finally {loading = false; prev.disabled = next.disabled = false;}
  }
  back.onclick = () => {offset -= 100; showLines();};
  more.onclick = () => {offset += 100; showLines();};
  prev.onclick = () => run(() => showFile(page-1));
  next.onclick = () => run(() => showFile(page+1));
  open.hidden = false;
  open.onclick = () => run(async () => {
    form.hidden = !form.hidden;
    if (!form.hidden && !file) await showFile(1);
  });
  form.onsubmit = event => {
    event.preventDefault();
    run(async () => {
      const selected = lines[Number(select.value)];
      if (loading || !file || !selected) return;
      const position = {...refs,position_type:"text",old_path:file.old_path,new_path:file.new_path,
        old_line:selected.old_line,new_line:selected.new_line};
      submit.disabled = true;
      try {
        const response = await sendJson(url+"/discussions",{position,body:form.elements.body.value});
        await add(await response.json());
        form.elements.body.value = "";
        form.hidden = true;
      } finally {submit.disabled = false;}
    });
  };
}

const protectionLevels={0:"Никто",30:"Участники с правом записи",40:"Сопровождающие и владельцы"};
async function protectionRules(url) {
  const items=[];
  for (let page=1; ; page++) {
    const rules=await json(url+"?per_page=100&page="+page);
    items.push(...rules);
    if (rules.length<100) return items;
  }
}
async function tagRules(canManage) {
  const url=projectApi+"/protected_tags";
  const list=byId("tag-rule-list");
  list.replaceChildren();
  for (const rule of await protectionRules(url)) {
    const row=node("li","",list);
    node("code",rule.name,row);
    node("small",protectionLevels[rule.create_access_levels[0].access_level],row);
    if (canManage) action(row,"Снять защиту тега",async()=>{
      await sendJson(url+"/"+encodeURIComponent(rule.name),undefined,"DELETE");
      await tagRules(true);
    });
  }
  if (!list.children.length) node("li","Защищённых тегов пока нет.",list);
  const form=byId("tag-rule-form");
  form.hidden=!canManage;
  form.onsubmit=event=>{
    event.preventDefault();
    run(async()=>{
      await sendJson(url,{name:form.elements.pattern.value,create_access_level:Number(form.elements.level.value)});
      form.reset();
      await tagRules(true);
    });
  };
}
async function settings(project) {
  if (!project) project = await json(projectApi);
  document.title = projectTitle(project, repoText("Settings", "Настройки"));
  const api = nativeProject;
  const rulesUrl=projectApi+"/protected_branches";
  configureExport(project.id, effectiveLevel(project)>=40);
  const frozen = project.archived || Boolean(project.marked_for_deletion_on);
  const owner = effectiveLevel(project)>=50;
  const canManage = effectiveLevel(project)>=40 && !frozen;
  const actions = byId("project-state-actions");
  actions.replaceChildren();
  actions.hidden = !owner;
  if (owner) {
    const target = "/api/v4/projects/" + project.id;
    const change = async (path, method = "POST") => {
      await sendJson(target + path, undefined, method);
      const updated = await json(target);
      location.href = updated.web_url + "?view=settings";
    };
    if (project.marked_for_deletion_on) {
      action(actions, "Восстановить проект", () => change("/restore"));
      action(actions, "Удалить проект навсегда", async () => {
        const path = project.path_with_namespace;
        const confirmPath = window.prompt("После удаления проект нельзя восстановить. Введите полный путь проекта для подтверждения.\n" + path);
        if (confirmPath === null) return;
        if (confirmPath !== path) throw new Error("Путь проекта не совпадает.");
        await sendJson(target + "?" + new URLSearchParams({permanently_remove:"true", full_path:path}), undefined, "DELETE");
        location.href = "/dashboard/projects";
      });
    } else {
      action(actions, project.archived ? "Вернуть из архива" : "Архивировать проект",
        () => change(project.archived ? "/unarchive" : "/archive"));
      action(actions, "Пометить на удаление", async () => {
        if (window.confirm("Пометить проект на удаление и закрыть запись?")) await change("", "DELETE");
      });
    }
  }
  const identity=byId("project-identity");
  identity.hidden=!canManage;
  if (!identity.hidden) {
    const fields=identity.elements;
    fields.title.value=project.name;
    fields.path.value=project.path;
    fields.visibility.value=project.visibility;
    for (const field of [fields.title, fields.path, fields.visibility]) {
      field.disabled=!owner;
      field.closest("label").hidden=!owner;
    }
    fields.issues_access_level.value=project.issues_access_level;
    identity.onsubmit=event=>{
      event.preventDefault();
      run(async()=>{
        const changes={};
        if (fields.title.value!==project.name) changes.name=fields.title.value;
        if (fields.path.value!==project.path) changes.path=fields.path.value;
        if (fields.visibility.value!==project.visibility) changes.visibility=fields.visibility.value;
        if (fields.issues_access_level.value!==project.issues_access_level)
          changes.issues_access_level=fields.issues_access_level.value;
        if (!Object.keys(changes).length) return;
        const updated=await (await sendJson("/api/v4/projects/"+project.id,changes,"PUT")).json();
        location.href=updated.web_url+"?view=settings";
      });
    };
  }
  const transfer=byId("transfer-project");
  transfer.hidden=!owner || frozen;
  if (!transfer.hidden) {
    const input=transfer.elements.namespace;
    let timer;
    async function suggest() {
      const term=input.value;
      const groups=await json(projectApi+"/transfer_locations?"+new URLSearchParams({search:term,per_page:"20"}));
      if(term!==input.value) return;
      const list=byId("transfer-groups");
      list.replaceChildren();
      for(const group of groups) node("option",group.name,list).value=group.full_path;
    }
    input.onfocus=()=>run(suggest);
    input.oninput=()=>{clearTimeout(timer);timer=setTimeout(()=>run(suggest),180);};
  }
  transfer.onsubmit=e=>{e.preventDefault();run(async()=>{
    const moved=await (await sendJson("/api/v4/projects/"+project.id+"/transfer",{namespace:transfer.elements.namespace.value},"PUT")).json();
    location.href=moved.web_url+"?view=settings";
  });};
  const policy=byId("discussion-policy");
  policy.hidden=!canManage;
  policy.elements.required.checked=project.only_allow_merge_if_all_discussions_are_resolved;
  policy.elements.squash_option.value=project.squash_option;
  policy.elements.merge_method.value=project.merge_method || "";
  policy.onsubmit=e=>{e.preventDefault();run(async()=>{
    const settings={only_allow_merge_if_all_discussions_are_resolved:policy.elements.required.checked,squash_option:policy.elements.squash_option.value};
    if (policy.elements.merge_method.value) settings.merge_method=policy.elements.merge_method.value;
    await sendJson(projectApi,settings,"PUT");
    notice("Правило слияния сохранено.");
  });};
  byId("settings-view").hidden = false;
  const list = byId("rule-list");
  list.replaceChildren();
  const rules=await protectionRules(rulesUrl);
  for (const rule of rules) {
    const row = node("li", "", list);
    node("code",rule.name,row);
    node("small","Запись · "+protectionLevels[rule.push_access_levels[0].access_level]+
      " · Слияние · "+protectionLevels[rule.merge_access_levels[0].access_level]+(rule.allow_force_push?" · Разрешён force push":""),row);
    if (canManage) action(row, "Снять защиту", async () => {
      await sendJson(rulesUrl+"/"+encodeURIComponent(rule.name),undefined,"DELETE");
      await settings();
    });
  }
  if (!rules.length) node("li", "Правил защиты пока нет.", list);
  const form = byId("rule-form");
  form.hidden = !canManage;
  await tagRules(canManage);
  byId("members-view").hidden = !canManage;
  if (!canManage) return;
  form.onsubmit = event => {
    event.preventDefault();
    run(async () => {
      await sendJson(rulesUrl,{name:form.elements.pattern.value,push_access_level:Number(form.elements.push.value),
        merge_access_level:Number(form.elements.merge.value),allow_force_push:form.elements.force.checked});
      form.reset();
      await settings();
    });
  };
  const membersUrl = api + "/members";
  const members = await json(membersUrl);
  const roster = byId("member-list");
  roster.replaceChildren();
  const memberForm = byId("member-form");
  let editingUser;
  for (const member of members) {
    const row = node("li","",roster);
    const roles = {owner:"Владелец",maintainer:"Сопровождение",reader:"Чтение",writer:"Запись"};
    node("span",member.username + " · " + roles[member.role],row);
    if (member.expires_at) node("small","До "+member.expires_at+" (UTC)",row);
    if (member.direct_role) action(row,"Изменить доступ",()=>{
      editingUser=member.username;
      memberForm.elements.username.value=member.username;
      memberForm.elements.role.value=member.direct_role;
      memberForm.elements.expires_at.value=member.direct_expires_at || "";
      memberForm.elements.role.focus();
    });
    if (member.inherited) node("small","Доступ через группу",row);
    if (member.removable) action(row, "Удалить", async () => {
      await sendJson(membersUrl+"/"+encodeURIComponent(member.username),undefined,"DELETE");
      await settings();
    });
  }
  // The fragment target was hidden when the browser performed its initial scroll.
  if (location.hash === "#members-view" && !memberForm.onsubmit && document.activeElement === document.body) {
    memberForm.elements.username.focus();
  }
  memberForm.onsubmit = event => {
    event.preventDefault();
    run(async () => {
      const username=memberForm.elements.username.value;
      const grant={role:memberForm.elements.role.value};
      const date=memberForm.elements.expires_at.value;
      if (date || editingUser===username) grant.expires_at=date || null;
      await sendJson(membersUrl+"/"+encodeURIComponent(username),grant,"PUT");
      memberForm.reset();
      await settings();
    });
  };
}
let exportPoll;
function configureExport(id, allowed) {
  clearTimeout(exportPoll);
  const panel=byId("export-project");
  panel.hidden=!allowed;
  if (!allowed) return;
  const button=panel.querySelector("button");
  const link=panel.querySelector("a");
  const status=panel.querySelector('[role="status"]');
  const endpoint="/api/v4/projects/"+id+"/export";
  async function refresh() {
    const data=await json(endpoint);
    const state=data.export_status;
    status.textContent=({queued:"Экспорт в очереди.",started:"Готовим архив.",failed:"Не удалось подготовить архив.",finished:"Архив готов."})[state]||"";
    link.hidden=state!=="finished";
    if (!link.hidden) link.href=endpoint+"/download";
    button.disabled=state==="started" || state==="queued";
    if (button.disabled) exportPoll=setTimeout(()=>run(refresh),2000);
  }
  button.onclick=()=>run(async()=>{
    button.disabled=true;
    try { await sendJson(endpoint); }
    finally { await refresh(); }
  });
  run(refresh);
}
function action(row, title, callback) {
  const button = node("button", title, row);
  button.type = "button";
  button.onclick = () => run(callback);
}
async function keys() {
  document.title = "SSH-ключи · GitCrab";
  const [account, items] = await Promise.all([json("/api/account"),json("/api/ssh-keys")]);
  const list = byId("key-list");
  list.replaceChildren();
  byId("keys").hidden = false;
  for (const key of items) {
    const row = node("li","",list);
    node("strong",key.title,row);
    node("small",key.fingerprint,row);
    const usage={auth:"Только для входа",signing:"Только для подписи",auth_and_signing:"Для входа и подписи"};
    const info=[usage[key.usage_type]];
    if (key.expires_at) info.push((new Date(key.expires_at)<=new Date()?"Истёк ":"Действует до ")+new Date(key.expires_at).toLocaleString());
    if (key.last_used_at) info.push("Последний вход "+new Date(key.last_used_at).toLocaleString());
    node("small",info.join(" · "),row);
    action(row,"Отозвать",async () => {
      await sendJson("/api/ssh-keys/"+key.id,undefined,"DELETE");
      await keys();
    });
  }
  if (!items.length) node("li","Ключей пока нет.",list);
  const form = byId("key-form");
  form.onsubmit = event => {
    event.preventDefault();
    run(async () => {
      const input={title:form.elements.title.value,public_key:form.elements.public_key.value,usage_type:form.elements.usage_type.value};
      if (form.elements.expires_at.value) input.expires_at=new Date(form.elements.expires_at.value).toISOString();
      await sendJson("/api/ssh-keys",input);
      form.reset();
      await keys();
    });
  };
  byId("host-fingerprint").textContent = account.ssh ? "Отпечаток ключа сервера · " + account.ssh.fingerprint : "";
}
const projectApi = "/api/v4/projects/" + encodeURIComponent(parts.map(decodeURIComponent).join("/"));
const issuesApi = projectApi + "/issues";
const issuePageGenerations = new WeakMap();
async function issuePages(url, list, more, render) {
  const generation = Symbol();
  issuePageGenerations.set(list,generation);
  const current = () => issuePageGenerations.get(list) === generation;
  list.replaceChildren();
  more.hidden = true;
  let next = 1;
  async function load() {
    const page = new URL(url,location.origin);
    page.searchParams.set("per_page","25");
    page.searchParams.set("page",next);
    more.disabled = true;
    try {
      const response = await requestApi(page,{cache:"no-store"});
      if (!current()) return;
      if (!response.ok) throw new Error("HTTP " + response.status);
      const items = await response.json();
      if (!current()) return;
      for (const item of items) render(item,node("li","",list));
      next = response.headers.get("X-Next-Page");
      more.hidden = !next;
    } finally { if (current()) more.disabled = false; }
  }
  more.onclick = () => run(load);
  await load();
}
async function choices(select, url, field, selected) {
  let page = "1";
  const choice = (label,value) => {
    const option = new Option(label,value);
    select.add(option);
    return option;
  };
  if (selected) {
    choice(selected[field],selected.id);
    select.value = selected.id;
  }
  async function load() {
    const batch=new URL(url,location.origin);
    batch.searchParams.set("per_page",50); batch.searchParams.set("page",page);
    const response = await requestApi(batch,{cache:"no-store"});
    if (!response.ok) throw new Error("HTTP "+response.status);
    const listed = new Set(Array.from(select.options, option => option.value));
    for (const member of await response.json()) {
      if (!listed.has(String(member.id))) choice(member[field],member.id);
    }
    page = response.headers.get("X-Next-Page");
    if (page) choice("Ещё варианты…","more");
  }
  let last = select.value;
  select.onchange = () => {
    if (select.value!=="more") {last=select.value; return;}
    select.querySelector('option[value="more"]').remove();
    select.value=last;
    run(load);
  };
  await load();
}

async function writableProject() {
  const project = await json(projectApi);
  return effectiveLevel(project)>=30;
}

async function metadataForm(form, issue, targetApi=projectApi) {
  for (const name of ["labels","assignee_id","milestone_id"]) {
    const field=form.elements[name];
    field.disabled=false;
    field.closest("label").hidden=false;
  }
  form.elements.labels.value=issue ? issue.labels.join(", ") : "";
  await Promise.all([
    choices(form.elements.assignee_id,targetApi+"/members/all","username",issue && issue.assignee),
    choices(form.elements.milestone_id,targetApi+"/milestones?state=active&include_ancestors=true","title",issue && issue.milestone)
  ]);
}

function itemPayload(form, previous) {
  const data=Object.fromEntries(new FormData(form));
  if (form.elements.confidential) data.confidential = form.elements.confidential.checked;
  if (data.assignee_id!==undefined) data.assignee_id=Number(data.assignee_id);
  if (data.milestone_id!==undefined) data.milestone_id=Number(data.milestone_id);
  if (previous) {
    if (data.milestone_id===(previous.milestone ? previous.milestone.id : 0)) delete data.milestone_id;
    if (data.title===previous.title) delete data.title;
    if (data.confidential===previous.confidential) delete data.confidential;
    if (data.description===previous.description) delete data.description;
    if (data.assignee_id===(previous.assignee ? previous.assignee.id : 0)) delete data.assignee_id;
    if (data.labels!==undefined) {
      const wanted=new Set(data.labels.split(",").map(s=>s.trim()).filter(Boolean));
      const added=[...wanted].filter(label=>!previous.labels.includes(label));
      const removed=previous.labels.filter(label=>!wanted.has(label));
      if (added.length) data.add_labels=added;
      if (removed.length) data.remove_labels=removed;
      delete data.labels;
    }
  }
  return data;
}

function itemMetadata(issue,container,view="issues") {
  if (issue.milestone) link(container,issue.milestone.title,projectPath+"?milestone="+issue.milestone.id);
  if (issue.assignee) node("small","Исполнитель · "+issue.assignee.username,container);
  if (!issue.labels.length) return;
  const group=node("div","",container);
  group.className="label-links";
  for (const label of issue.labels) {
    link(group,label,projectPath+"?"+new URLSearchParams({view,labels:label})).className="issue-label";
  }
}

function milestoneStatus(item) {
  const dates=[item.start_date,item.due_date].filter(Boolean).join(" → ");
  return [item.state==="closed" ? "Закрыт" : "Активен",dates].filter(Boolean).join(" · ");
}
async function milestones(id) {
  const catalog=projectApi+"/milestones";
  const editor=byId("milestone-edit");
  const item=id ? await json(catalog+"/"+encodeURIComponent(id)) : null;
  const canEdit=(!item || !item.group_id) && await writableProject();
  function open() {
    for (const field of ["title","description","start_date","due_date"]) editor.elements[field].value=item && item[field] || "";
    editor.hidden=false; editor.elements.title.focus();
  }
  byId("milestone-cancel").onclick=()=>{editor.hidden=true;};
  editor.onsubmit=e=>{e.preventDefault();run(async()=>{
    const changes=Object.fromEntries(new FormData(editor));
    for (const field of ["start_date","due_date"]) if (!changes[field]) changes[field]=null;
    if (item) for (const key of Object.keys(changes)) if (changes[key]===item[key]) delete changes[key];
    const saved=await (await sendJson(catalog+(item?"/"+item.id:""),changes,item?"PUT":"POST")).json();
    location.href=projectPath+"?milestone="+saved.id;
  });};
  if (!item) {
    byId("milestones-view").hidden=false;
    byId("milestone-new").hidden=!canEdit;
    byId("milestone-new").onclick=open;
    const filter=byId("milestone-search"), list=byId("milestone-list");
    async function search() {
      const q=new URLSearchParams(new FormData(filter));
      if (!q.get("state")) q.delete("state");
      await issuePages(catalog+"?"+q,list,byId("more-milestones"),(m,row)=>{
        link(row,m.title,projectPath+"?milestone="+m.id); node("small",milestoneStatus(m),row);
      });
      if (!list.children.length) node("li","Этапы не найдены.",list);
    }
    filter.onsubmit=e=>{e.preventDefault();run(search);};
    await search(); return;
  }
  byId("milestone-view").hidden=false;
  byId("milestone-title").textContent=item.title;
  byId("milestone-status").textContent=milestoneStatus(item);
  byId("milestone-description").textContent=item.description;
  const endpoint=catalog+"/"+item.id;
  const actions=byId("milestone-actions");
  if (canEdit) {
    action(actions,"Изменить этап",open);
    action(actions,item.state==="active"?"Закрыть этап":"Открыть этап",async()=>{
      await sendJson(endpoint,{state_event:item.state==="active"?"close":"activate"},"PUT"); location.reload();
    });
    action(actions,"Удалить этап",async()=>{
      if (!window.confirm("Удалить этап «"+item.title+"» из проекта?")) return;
      const response=await requestApi(endpoint,{method:"DELETE"});
      if (!response.ok) throw new Error("HTTP "+response.status);
      location.href=projectPath+"?view=milestones";
    });
  }
  async function children(key,path,marker) {
    const list=byId("milestone-"+key);
    await issuePages(endpoint+"/"+path,list,byId("more-milestone-"+key),(record,row)=>{
      link(row,marker+record.iid+" "+record.title,record.web_url);
    });
    if (!list.children.length) node("li",key==="issues"?"Задач пока нет.":"Запросов пока нет.",list);
  }
  await Promise.all([children("issues","issues","#"),children("reviews","merge_requests","!")]);
}

async function labelList() {
  byId("labels-view").hidden=false;
  const canEdit=await writableProject();
  const form=byId("label-edit"), search=byId("label-search"), list=byId("labels-list");
  let editing=null;
  function open(item) {
    editing=item;
    form.reset();
    if (item) {
      for (const field of ["name","color","description"]) form.elements[field].value=item[field];
    }
    form.hidden=false;
    form.elements.name.focus();
  }
  byId("label-new").hidden=!canEdit;
  byId("label-new").onclick=()=>open(null);
  byId("label-cancel").onclick=()=>{form.hidden=true;};
  async function refresh() {
    const q=new URLSearchParams(new FormData(search));
    q.set("with_counts","true");
    await issuePages(projectApi+"/labels?"+q,list,byId("more-labels"),(item,row)=>{
      const badge=link(row,item.name,projectPath+"?"+new URLSearchParams({view:"issues",labels:item.name}));
      badge.className="issue-label";
      badge.style.backgroundColor=item.color;
      badge.style.color=item.text_color;
      if (item.archived) node("small","В архиве",row);
      if (item.description) node("span",item.description,row);
      node("small","Открытые задачи · "+item.open_issues_count,row);
      link(row,"Открытые запросы · "+item.open_merge_requests_count,projectPath+"?"+new URLSearchParams({view:"reviews",labels:item.name,state:"opened"}));
      if (canEdit && item.is_project_label) {
        action(row,"Изменить",()=>open(item));
        action(row,"Удалить",async()=>{
          if (!window.confirm("Удалить метку «"+item.name+"» из проекта, его задач и запросов?")) return;
          const response=await requestApi(projectApi+"/labels/"+item.id,{method:"DELETE"});
          if (!response.ok) throw new Error("HTTP "+response.status);
          if (editing && editing.id===item.id) form.hidden=true;
          await refresh();
        });
      }
    });
    if (!list.children.length) node("li","Метки не найдены.",list);
  }
  form.onsubmit=event=>{event.preventDefault();run(async()=>{
    const data=Object.fromEntries(new FormData(form));
    if (editing) {data.new_name=data.name;delete data.name;}
    await sendJson(projectApi+"/labels"+(editing?"/"+editing.id:""),data,editing?"PUT":"POST");
    form.hidden=true; await refresh();
  });};
  search.onsubmit=event=>{event.preventDefault();run(refresh);};
  await refresh();
}

function subscriptionButton(parent, target, subscribed, translate) {
  const button = node("button","",parent);
  button.type = "button";
  button.dataset.testid = "issuable-subscription-toggle";
  function refresh() {
    button.textContent = subscribed ? translate("Unsubscribe","Отписаться") : translate("Subscribe","Подписаться");
  }
  refresh();
  button.onclick = () => run(async () => {
    button.disabled = true;
    try {
      const response = await requestApi(target+(subscribed?"/unsubscribe":"/subscribe"),{method:"POST"});
      if (response.status !== 201 && response.status !== 304) throw new Error("HTTP "+response.status);
      subscribed = !subscribed;
      refresh();
    } finally { button.disabled = false; }
  });
}

function todoButton(button, target) {
  button.onclick = () => run(async () => {
    const response = await requestApi(target+"/todo", {method:"POST"});
    if (response.status !== 201 && response.status !== 304) throw new Error("HTTP "+response.status);
    button.textContent = "В списке дел";
    button.disabled = true;
  });
}
const personalTitles = new Map([
  ["assigned-issues", "Назначенные мне задачи"],
  ["assigned-merge-requests", "Назначенные мне запросы на слияние"],
  ["todos", "Мой список дел"]
]);
async function personal() {
  const view = params.get("view");
  const todos = view === "todos";
  const complete = params.get("state") === "done";
  const title = personalTitles.get(view);
  byId("personal").hidden = false;
  byId("personal-title").textContent = title;
  document.title = title+" · GitCrab";
  byId("todo-tabs").hidden = !todos;
  const url = todos ? "/api/v4/todos?state="+(complete?"done":"pending") : "/api/dashboard/"+view;
  const list = byId("personal-list");
  await issuePages(url, list, byId("personal-more"), (item, row) => {
    const target = item.target;
    const path = todos ? item.project.path_with_namespace : item.project_path;
    const issue = todos ? item.target_type === "Issue" : view === "assigned-issues";
    link(row, path+(issue?" #":" !")+target.iid+" · "+target.title, item.target_url || target.web_url);
    if (todos && ["mentioned","directly_addressed"].includes(item.action_name)) {
      node("small","@"+item.author.username+" упоминает вас",row);
      if (item.body !== target.title) node("p",item.body,row);
    }
    if (todos && !complete) {
      const done = node("button", "Завершить", row);
      done.onclick = () => run(async () => {
        const response = await requestApi("/api/v4/todos/"+item.id+"/mark_as_done", {method:"POST"});
        if (!response.ok) throw new Error("HTTP "+response.status);
        await personal();
      });
    }
  });
  const all = byId("todo-done-all");
  all.hidden = !todos || complete || !list.children.length;
  all.onclick = () => run(async () => {
    const response = await requestApi("/api/v4/todos/mark_as_done",{method:"POST"});
    if (!response.ok) throw new Error("HTTP "+response.status);
    await personal();
  });
  if (!list.children.length) node("li", todos?"Дел пока нет.":"Назначений пока нет.", list);
}
async function profile() {
  const id = params.get("profile");
  const user = await json(id==="me" ? "/api/v4/user" : "/api/v4/users/"+encodeURIComponent(id));
  document.title = user.name+" · GitCrab";
  byId("profile").hidden = false;
  byId("profile-name").textContent = user.name;
  byId("profile-username").textContent = "@"+user.username;
  byId("profile-id").textContent = user.id;
  byId("profile-avatar").src = user.avatar_url;
  for (const field of ["pronouns", "bio"]) {
    const element = byId("profile-"+field);
    element.textContent = user[field] || "";
    element.hidden = !user[field];
  }
  const email = byId("profile-email");
  email.textContent = user.public_email || "";
  byId("profile-email-label").hidden = email.hidden = !user.public_email;
  const status = await json("/api/v4/users/"+encodeURIComponent(user.id)+"/status");
  if (!status.emoji) return;
  const [{mountProfileStatus},emoji] = await Promise.all([
    loadGitLabUI("issuable"), dashboard.statusEmoji(status.emoji),
  ]);
  mountProfileStatus(byId("profile-status"),status,emoji);
}
const repositorySettings = separator >= 2 && pathParts.slice(separator+1,separator+3).join("/") === "settings/repository";
run(snippetRoute() || dashboardRoute() || (separator>=2 && pathParts[separator+1]==="boards" ? () => issueBoards(false) : repositorySettings ? repositorySettingsPage : separator>=2 && ["branches","tags"].includes(pathParts[separator+1]) ? referencePage : projectPath ? project : params.has("profile") ? profile : params.has("group") ? groupPage : personalTitles.has(params.get("view")) ? personal : params.get("view")==="keys" ? keys : index));
