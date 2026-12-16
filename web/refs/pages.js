/* Canonical branch and tag browser pages, backed by the repository's real refs. */
async function referencePage() {
  const screen=document.getElementById("ref-page");
  const [kind,...tail]=pathParts.slice(separator+1);
  const projectRoot="/"+pathParts.slice(0,separator).join("/");
  const projectID=encodeURIComponent(pathParts.slice(0,separator).map(decodeURIComponent).join("/"));
  const api="/api/v4/projects/"+projectID;
  const base=projectRoot+"/-/";const url=base+kind;
  const branch=kind==="branches";
  const action=tail.map(decodeURIComponent).join("/");
  const query=new URLSearchParams(location.search);
  const project=await json(api);
  const branchApi="/api/projects/"+encodeURIComponent(namespacePath)+"/"+encodeURIComponent(project.path)+"/repository";
  const level=effectiveLevel(project);
  const writable=level>=30 && !project.archived && !project.marked_for_deletion_on;
  const encoded=s=>s.split("/").map(encodeURIComponent).join("/");
  const createUrl=url+"/new";
  const title=action==="new" ? (branch?"New branch":"New tag") : (branch?"Branches":action||"Tags");
  document.title=title+" · "+project.path_with_namespace+" · GitCrab";
  screen.hidden=false;
  function el(tag,label,parent,cls) {
    const e=document.createElement(tag);if(label!=null)e.textContent=label;if(cls)e.className=cls;
    if(parent)parent.append(e); return e;
  }
  function anchor(label,href,parent,cls) {
    const a=el("a",label,parent,cls);a.href=href;return a;
  }
  function icon(name) {
    const ns="http://www.w3.org/2000/svg";const s=document.createElementNS(ns,"svg");
    s.setAttribute("class","ref-icon"); s.setAttribute("aria-hidden","true");
    const u=document.createElementNS(ns,"use");u.setAttribute("href","/assets/shell/icons.svg#"+name);s.append(u);return s;
  }
  function button(label,parent,cls) {
    const b=el("button",label,parent,cls);b.type="button";return b;
  }
  const ui = await loadGitLabUI("refs");
  const openDeletion = action !== "new" && writable
    ? ui.mountDeletion(el("div",null,screen), {
        branch,
        removed: () => location.assign(url),
        failed: (message) => notice(message),
      })
    : null;

  function smallMenu(label,symbol,parent) {
    const box=el("details",null,parent,"ref-dropdown"),toggle=el("summary",null,box,"ref-button");
    toggle.setAttribute("aria-label",label);toggle.title=label; toggle.append(icon(symbol));
    if (symbol==="download") toggle.append(icon("chevron-down"));
    const panel=el("div",null,box,"ref-dropdown-panel");return panel;
  }
  function age(date) {
    const seconds=(Date.now()-Date.parse(date))/1000;
    const spans=[[31556952,"year"],[2629746,"month"],[86400,"day"],[3600,"hour"],[60,"minute"]];
    const [step,unit]=spans.find(([limit])=>Math.abs(seconds)>=limit)||[1,"second"];
    return new Intl.RelativeTimeFormat("en",{numeric:"always"}).format(-Math.floor(seconds/step),unit);
  }
  function copy(name,parent,label) {
    const b=button(null,parent,"ref-copy");b.title=label; b.setAttribute("aria-label",label);b.append(icon("copy-to-clipboard"));
    b.onclick=async()=>{try{await navigator.clipboard.writeText(name);b.title="Copied";}catch{notice("Unable to copy to clipboard");}};
  }
  function commitInfo(commit,parent) {
    if(!commit) {el("p","Can't find HEAD commit for this tag",parent,"ref-meta");return;}
    const meta=el("div",null,parent,"ref-meta"),href=base+"commit/"+commit.id;
    anchor(commit.short_id,href,meta,"ref-sha"); meta.append(" · ");anchor(commit.title,href,meta);
    meta.append(" · ");const t=el("time",age(commit.committed_date),meta);t.dateTime=commit.committed_date;t.title=commit.committed_date;
  }
  function download(name,parent) {
    const reference = branch ? "refs/heads/"+name : "refs/tags/"+name;
    ui.mountDownload(el("span",null,parent),gitLabArchiveLinks(api,reference));
  }
  const deleteEndpoint = item => api+"/repository/"+kind+"/"+encodeURIComponent(item.name);
  const deleteTag = item => openDeletion({ name: item.name, endpoint: deleteEndpoint(item) });
  const divergenceTargets = new Map();
  function row(item,parent) {
    const r=el("li",null,parent,"ref-entry");r.dataset.testid=branch?"branch-container":"tag-row";r.dataset.qaName=item.name;
    const content=el("div",null,r,"ref-entry-content");const title=el("div",null,content,"ref-name");
    if(!branch)title.append(icon("tag"));
    const href=branch?base+"tree/"+encoded(item.name)+"?ref_type=heads":base+"tags/"+encoded(item.name);
    const label=anchor(item.name,href,title);label.dataset.testid=branch?"branch-link":"tag-name";
    copy(item.name,title,"Copy "+(branch?"branch":"tag")+" name");
    if(item.default)el("span","default",title,"ref-badge ref-default");
    if(item.protected)el("span","protected",title,"ref-badge");
    commitInfo(item.commit,content);
    if(!branch && item.release) {
      const release=anchor(item.release.name||item.name,projectRoot+"?"+new URLSearchParams({release:item.name}),content);
      release.dataset.testid="release-link";
    }
    if(!branch && item.message)el("pre",item.message,content,"ref-tag-message");
    if (branch && !item.default) divergenceTargets.set(item.name, el("div",null,r,"branch-divergence"));
    const actions=el("div",null,r,"ref-actions");download(item.name,actions);
    if (branch) {
      ui.mountBranchActions(el("span",null,actions), {
        branchName: item.name,
        defaultBranchName: project.default_branch || "",
        canDeleteBranch: writable && !item.default && (!item.protected || level>=40),
        isProtectedBranch: Boolean(item.protected),
        merged: Boolean(item.merged),
        comparePath: projectRoot+"?"+new URLSearchParams({view:"compare",from:project.default_branch||"HEAD",to:item.name}),
        deletePath: deleteEndpoint(item),
      });
    } else if (writable && !item.protected) {
      const menu=smallMenu("More actions","ellipsis_v",actions);
      const remove=button("Delete tag",menu);
      remove.dataset.testid="delete-tag-button";
      remove.onclick=()=>deleteTag(item);
    }
  }
  function branchDivergence() {
    if (!divergenceTargets.size || !project.default_branch) return;
    const observer = new ResizeObserver(([entry]) => {
      if (entry.contentRect.width < 992) return;
      observer.disconnect();
      run(async () => {
        const params = new URLSearchParams();
        for (const name of divergenceTargets.keys()) params.append("names[]",name);
        const rows = Object.entries(await json(branchApi+"/branch-divergence?"+params));
        const maxCommits = Math.max(100,...rows.flatMap(([,row])=>[row.behind,row.ahead]));
        for (const [name,data] of rows) {
          const element = divergenceTargets.get(name);
          ui.mountBranchDivergence(element, {
            defaultBranch:project.default_branch, aheadCount:data.ahead, behindCount:data.behind, maxCommits,
          });
        }
      });
    });
    observer.observe(screen);
  }
  function empty(title,description,illustration="empty") {
    const box=el("div",null,screen,"ref-empty");
    const img=el("img",null,box);img.alt="";img.width=120;img.height=120;img.src="/assets/refs/"+illustration+".svg";
    el("h2",title,box);
    if(description)el("p",description,box);
    return box;
  }
  function newButton(parent) {
    if(writable){const a=anchor(branch?"New branch":"New tag",createUrl,parent,"ref-button ref-primary");if(!branch)a.dataset.testid="new-tag-button";}
  }
  function filterBar(destination, sortOptions = []) {
    const region = el("div",null,screen,"ref-filter");
    region.dataset.testid = branch ? "ce-branch-filter" : "ce-tag-filter";
    ui.mountFilter(region, { branch, destination, sortOptions, sortedBy: query.get("sort") || sortOptions[0]?.[0] });
  }
  function pagination(page,pages) {
    if(pages<=1) return;
    const nav=el("div",null,screen,"ref-pagination");
    const pageUrl=n=>{const p=new URLSearchParams(query);p.set("page",String(n));return location.pathname+"?"+p;};
    if(page>1)anchor("Previous",pageUrl(page-1),nav,"ref-button");
    el("span",page+" / "+pages,nav);if(page<pages)anchor("Next",pageUrl(page+1),nav,"ref-button");
  }
  async function branches() {
    const state=action||"overview";
    const line=el("div",null,screen,"ref-headline");el("h1","Branches",screen,"ref-sr-only");
    const tabs=el("div",null,line,"ref-tabs");
    for(const tab of ["overview","active","stale","all"]){
      const a=anchor(tab[0].toUpperCase()+tab.slice(1),url+(tab==="overview"?"":"/"+tab),tabs);
      if(state===tab)a.setAttribute("aria-current","page");
    }
    const actions=el("div",null,line,"ref-actions");
    if(effectiveLevel(project)>=40){const a=anchor("View branch rules",base+"settings/repository#branch-rules",actions,"ref-button ref-quiet");a.dataset.testid="view-branch-rules";}
    newButton(actions);
    filterBar(url+"/"+(state==="overview"?"all":state),state==="overview"?[]:[
      ...(state==="stale"?[["updated_asc","Oldest updated"],["updated_desc","Last updated"]]:[["updated_desc","Last updated"],["updated_asc","Oldest updated"]]),["name_asc","Name"]
    ]);
    const opts=new URLSearchParams(query);opts.set("state",state);
    const listing=await json(branchApi+"/branch-list?"+opts);
    let count=0;
    for(const {state:mode,branches,total} of listing.groups){
      if(!branches.length)continue;
      const panel=state==="overview"?el("section",null,screen,"ref-panel"):screen;
      if(state==="overview")el("h2",mode==="active"?"Active branches":"Stale branches",panel);
      const list=el("ul",null,panel,"ref-list");list.dataset.testid="all-branches-container";
      for(const item of branches){row(item,list);count++;}
      if(state==="overview" && branches.length<total)anchor("Show more "+mode+" branches",url+"/"+mode,panel,"ref-more");
    }
    if(!count)empty(query.get("search")?"No search results":"No branches to show");
    pagination(listing.page,listing.pages);
    branchDivergence();
  }
  async function tags() {
    const opts=new URLSearchParams({per_page:"20",page:query.get("page")||"1"});
    if(query.get("search"))opts.set("search",query.get("search"));
    const sort=query.get("sort")||"updated_desc";
    const [field,order]=sort.split("_");opts.set("order_by",["updated","name","version"].includes(field)?field:"updated");opts.set("sort",order==="asc"?"asc":"desc");
    const response=await requestApi(api+"/repository/tags?"+opts);
    if(!response.ok)throw new Error("HTTP "+response.status);
    const items=await response.json();
    if(!items.length && !query.get("search") && opts.get("page")==="1"){
      const box=empty("Repository has no tags yet","Use git tag command to add a new one:","empty-tags");box.dataset.testid="tags-empty-state";
      el("code","git tag -a v1.4 -m 'version 1.4'",box);newButton(box);return;
    }
    const head=el("div",null,screen,"ref-headline");el("h1","Tags",head);newButton(head);
    el("p","Tags give the ability to mark specific points in history as being important",screen,"ref-description");
    filterBar(url);
    const list=el("ul",null,screen,"ref-list");
    items.forEach(item=>row(item,list));if(!items.length)empty("No search results");
    pagination(Number(opts.get("page")),Number(response.headers.get("x-total-pages")||1));
  }
  async function create() {
    const h=el("h1",title,screen,"ref-form-heading");h.dataset.testid="page-heading";
    if(!branch){const p=el("p",null,screen,"ref-description");p.append("Do you want to create a release with the new tag? You can do that in the ");anchor("new release page",projectRoot+"?view=releases",p);p.append(".");}
    const form=el("form",null,screen,"ref-form");const nameLabel=el("label",branch?"Branch name":"Tag name",form);
    const name=el("input",null,nameLabel);name.name=branch?"branch_name":"tag_name";name.id=name.name;name.required=true;
    if(!branch)name.dataset.testid="tag-name-field";
    const label=el("label","Create from",form);label.htmlFor="ref-select";
    const selector=el("div",null,form,"ref-selector-field");
    selector.dataset.testid="ce-ref-selector";
    ui.mountRefSelector(selector, {
      projectId: String(project.id),
      selected: query.get("ref") || (project.default_branch ? "refs/heads/"+project.default_branch : ""),
      defaultBranch: project.default_branch,
      inputName: "ref",
    });
    el("p","Existing branch name, tag, or commit SHA",form,"ref-hint");
    let message;
    if(!branch){const field=el("label","Message",form);message=el("textarea",null,field);message.dataset.testid="tag-message-field";el("p","Optionally, add a message to the tag. Leaving this blank creates a lightweight tag.",form,"ref-hint");}
    const error=el("div",null,form,"ref-error");error.setAttribute("role","alert");
    const actions=el("div",null,form,"ref-actions");const submit=button(branch?"Create branch":"Create tag",actions,"ref-button ref-primary");
    submit.type="submit";if(!branch)submit.dataset.testid="create-tag-button";anchor("Cancel",url,actions,"ref-button");
    form.onsubmit=async e=>{
      e.preventDefault();submit.disabled=true;error.textContent="";
      try {
        const ref=new FormData(form).get("ref");
        const payload=branch?{branch:name.value,ref}:{tag_name:name.value,ref,message:message.value||null};
        const response=await fetch(api+"/repository/"+kind,{method:"POST",headers:{"Content-Type":"application/json"},body:JSON.stringify(payload)});
        if(!response.ok){let message=await response.text();try{message=JSON.parse(message).message||message;}catch{}throw new Error(message);}
        const saved=await response.json();location.assign(branch?base+"tree/"+encoded(saved.name)+"?ref_type=heads":url+"/"+encoded(saved.name));
      } catch(e){error.textContent=e.message;submit.disabled=false;name.setAttribute("aria-invalid","true");}
    };
    name.focus();
  }
  async function tagDetail() {
    const item=await json(api+"/repository/tags/"+encodeURIComponent(action));
    const head=el("div",null,screen,"ref-headline");
    const h=el("h1",null,head,"ref-tag-title");
    const name=el("span",null,h,"ref-tag-name");name.append(icon("tag"),document.createTextNode(item.name));name.dataset.testid="tag-name-content";
    if(item.protected)el("span","protected",h,"ref-badge");
    const content=el("div",null,screen,"ref-tag-details");
    commitInfo(item.commit,content);
    const links=el("div",null,content,"ref-actions");
    if(item.release) {
      const release=anchor(item.release.name||item.name,projectRoot+"?"+new URLSearchParams({release:item.name}),links,"ref-button");
      release.dataset.testid="release-link";
    } else if(writable) anchor("Create release",projectRoot+"?view=releases",links,"ref-button");
    for (const [label,kind,symbol] of [["Browse files","tree","folder-open"],["Browse commits","commits","history"]]) {
      const a=anchor(null,base+kind+"/"+encoded(item.name)+"?ref_type=tags",links,"ref-button");a.title=label;a.setAttribute("aria-label",label);a.append(icon(symbol));
    }
    download(item.name,links);
    if(writable && !item.protected){const b=button("Delete tag",links,"ref-button");b.onclick=()=>deleteTag(item);}
    if(item.message){const msg=el("pre",item.message,screen,"ref-tag-message");msg.dataset.testid="tag-message-content";}
  }
  if(action==="new") await create();
  else if(branch)await branches();
  else if(action)await tagDetail();
  else await tags();
}
