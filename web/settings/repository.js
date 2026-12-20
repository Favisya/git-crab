"use strict";

async function repositorySettingsPage() {
  const page = byId("repository-settings-page");
  const projectApi = "/api/v4/projects/" + encodeURIComponent(namespacePath + "/" + decodeURIComponent(projectName));
  const settingsUrl = projectPath + "/-/settings/repository";
  const detailUrl = settingsUrl + "/branch_rules";
  const details = location.pathname.endsWith("/branch_rules");
  const selected = new URLSearchParams(location.search).get("branch");
  const project = await json(projectApi);
  document.title = projectTitle(project, details ? "Branch rule details" : repoText("Repository · Settings", "Репозиторий · Настройки"));
  page.hidden = false;

  function tag(name, parent, label, className) {
    const element = document.createElement(name);
    if (label != null) element.textContent = label;
    if (className) element.className = className;
    parent.append(element);
    return element;
  }
  function button(parent, label, action, testid) {
    const control = tag("button", parent, label, "settings-button");
    control.type = "button";
    if (testid) control.dataset.testid = testid;
    if (action) control.onclick = action;
    return control;
  }
  function link(parent, label, url) {
    const anchor = tag("a", parent, label);
    anchor.href = url;
    return anchor;
  }
  function more(parent, text, url) {
    parent.append(" ");
    return link(parent, text, url);
  }
  function icon(parent, name) {
    const ns = "http://www.w3.org/2000/svg";
    const svg = document.createElementNS(ns, "svg");
    svg.setAttribute("aria-hidden", "true");
    const use = document.createElementNS(ns, "use");
    use.setAttribute("href", "/assets/icons-c33971e20f30a791de3ca935bad7098d65eac64b537ff98fed28c2589f917fd9.svg#" + name);
    svg.append(use);
    parent.append(svg);
  }
  function failure(error) {
    const message = error instanceof Error ? error.message : String(error);
    const alert = page.querySelector(".settings-error") || tag("p", page, "", "settings-error");
    alert.setAttribute("role", "alert");
    alert.textContent = message;
    page.prepend(alert);
  }
  async function submit(url, method, body) {
    const options = {method};
    if (body) {
      options.headers = {"Content-Type": "application/json"};
      options.body = JSON.stringify(body);
    }
    const response = await fetch(url, options);
    if (response.ok) return;
    const text = await response.text();
    let message = text;
    try { message = JSON.parse(text).message || text; } catch {}
    throw new Error(typeof message === "string" ? message : JSON.stringify(message));
  }
  function act(control, action) {
    control.disabled = true;
    Promise.resolve().then(action).catch(failure).finally(() => {control.disabled = false;});
  }
  async function getRules(kind) {
    const rules = [];
    let part = 1;
    do {
      const response = await fetch(projectApi + "/protected_" + kind + "?per_page=100&page=" + part);
      if (!response.ok) throw new Error("Unable to read protected " + kind + " (" + response.status + ")");
      rules.push(...await response.json());
      part = Number(response.headers.get("x-next-page"));
    } while (part);
    return rules;
  }
  let branches, tags;
  async function reload() {
    [branches,tags] = await Promise.all([getRules("branches"), getRules("tags")]);
  }
  const roles = new Map([[40,"Maintainers"], [30,"Developers + Maintainers"], [0,"No one"]]);
  const currentLevel = (rule, field) => rule[field + "_access_levels"][0].access_level;
  const branchDoc = "https://docs.gitlab.com/user/project/repository/branches/protected/";
  const tagDoc = "https://docs.gitlab.com/user/project/protected_tags/";
  const rulesDoc = "https://docs.gitlab.com/user/project/repository/branches/branch_rules/";
  const detailsPath = name => detailUrl + "?" + new URLSearchParams({branch:name});
  const editUrl = name => nativeProject + "/settings/branch-rules/" + encodeURIComponent(name);
  async function updateBranch(name, field, value) {
    await submit(editUrl(name), "PATCH", {[field]:value});
    await refresh();
  }
  function closeMenus(except) {
    page.querySelectorAll(".settings-popup:not([hidden])").forEach(list => {
      if (list === except) return;
      list.hidden = true;
      list.parentElement.querySelector("[aria-expanded]")?.setAttribute("aria-expanded","false");
    });
  }
  page.addEventListener("click", event => {
    if (!event.target.closest(".settings-dropdown")) closeMenus();
  });
  page.addEventListener("keydown", event => {
    if (event.key !== "Escape") return;
    const menu = event.target.closest(".settings-dropdown");
    if (menu) { closeMenus(); menu.querySelector("button")?.focus(); }
  });
  function dropdown(parent, name, testid, label) {
    const box = tag("div", parent, null, "settings-dropdown");
    const toggle = button(box, name, () => {
      const open = list.hidden;
      closeMenus();
      list.hidden = !open;
      toggle.setAttribute("aria-expanded",String(open));
      if (open) list.querySelector("input,button")?.focus();
    });
    if (testid) toggle.dataset.testid = testid;
    toggle.classList.add("settings-dropdown-toggle");
    toggle.setAttribute("aria-expanded","false");
    toggle.setAttribute("aria-label", label || name);
    const text = tag("span",toggle,name);
    toggle.firstChild.remove();
    icon(toggle,"chevron-down");
    const list = tag("div", box, null, "settings-popup");
    list.hidden = true;
    return {box,toggle,list,text};
  }
  function rolePicker(parent, field, value, onChange, formControl = false) {
    const label = {create:"Allowed to create",merge:"Allowed to merge",push:"Allowed to push and merge"}[field];
    const menu = dropdown(parent, roles.get(value) || "Select", null, label);
    if (formControl) menu.box.dataset.testid = "allowed-to-" + field + "-dropdown";
    menu.toggle.classList.add("js-allowed-to-" + field);
    // The CE tag widget allows multiple selections and keeps its menu open for confirmation.
    if (field === "create") {
      menu.box.onclick = event => { if(event.target === menu.box) menu.toggle.click(); };
    }
    for (const [level, description] of roles) {
      button(menu.list, description, () => {
        menu.text.textContent = description;
        if (field !== "create") closeMenus();
        onChange(level);
      });
    }
    return menu;
  }
  function namePicker(parent, branch, onChange, defaultBranch = null) {
    const kind = branch ? "branches" : "tags";
    const defaultPicker = defaultBranch !== null;
    const label = defaultPicker ? defaultBranch : branch ? "Select branch or create wildcard" : "Select tag or create wildcard";
    const testid = defaultPicker ? "default-branch-dropdown" : branch ? "protected-branch-dropdown" : "tags-dropdown";
    const menu = dropdown(parent, label, testid, defaultPicker ? "Default branch" : label);
    menu.list.dataset.testid = testid + "-content";
    const input = tag("input",menu.list,null,"dropdown-input-field");
    input.type = "search"; input.placeholder = defaultPicker ? "Search branch" : branch ? "Search branches" : "Search protected tags";
    input.setAttribute("aria-label","Search");input.dataset.testid = "dropdown-input-field";
    const result = tag("div",menu.list,null,"settings-options");
    let generation = 0;
    function select(name) {
      menu.text.textContent = name; closeMenus(); menu.toggle.focus(); onChange(name);
    }
    async function load() {
      const token = ++generation, term = input.value.trim();
      result.replaceChildren();
      const existing = await json(projectApi + "/repository/" + kind + "?" + new URLSearchParams({search:term,per_page:30}));
      if (token !== generation) return;
      const protectedNames = new Set(defaultPicker ? [] : (branch ? branches : tags).map(rule=>rule.name));
      for (const row of existing.filter(row=>!protectedNames.has(row.name))) {
        button(result, row.name, () => select(row.name));
      }
      if (!defaultPicker && term && !protectedNames.has(term) && !existing.some(row=>row.name===term)) {
        button(result, "Create wildcard " + term, () => select(term));
      }
      if (!result.children.length) tag("small",result,"No matching results");
    }
    menu.toggle.addEventListener("click", () => { if (!menu.list.hidden) load().catch(failure); });
    input.oninput = () => load().catch(failure);
  }
  function removal(kind, rule, done) {
    const dialog = tag("dialog",page,null,"settings-confirm");
    const branch = kind === "branches";
    tag("h2",dialog,branch?"Unprotect branch":"Unprotect tag");
    tag("p",dialog,"Are you sure you want to unprotect " + rule.name + "?");
    const actions = tag("div",dialog,null,"settings-actions");
    button(actions,"Cancel",()=>dialog.close());
    const yes = button(actions,"Unprotect",()=>act(yes,async()=>{
      await submit(projectApi + "/protected_" + kind + "/" + encodeURIComponent(rule.name),"DELETE");
      dialog.close();
      await done();
    }));
    yes.classList.add("settings-danger");
    dialog.onclose = () => dialog.remove();
    dialog.showModal();
  }
  function form(parent, branch, onCancel, onDone, preferredName) {
    const form = tag("form",parent,null,"settings-form");
    const heading = branch ? "Protect a branch" : "Protect a tag";
    tag("h4",form,heading);
    const values = {name:preferredName || "",merge:null,push:null,create:null};
    function set(field, value) {
      values[field] = value;
      protect.disabled = !values.name || (branch ? values.merge === null || values.push === null : values.create === null);
    }
    function field(label) {
      const group = tag("div",form,null,"settings-field");
      tag("strong",group,label);return group;
    }
    const name = field(branch?"Branch:":"Tag");
    namePicker(name,branch,value=>set("name",value));
    const hint = tag("small",name);
    link(hint,"Wildcards",branch?branchDoc:tagDoc);hint.append(branch?" such as *-stable or production/* are supported. Branch names are case-sensitive.":" such as v* or *-release are supported.");
    if(branch) {
      rolePicker(field("Allowed to merge:"),"merge",values.merge,v=>set("merge",v),true);
      rolePicker(field("Allowed to push and merge:"),"push",values.push,v=>set("push",v),true);
    } else rolePicker(field("Allowed to create"),"create",values.create,v=>set("create",v),true);
    let force;
    if(branch) {
      const fieldset=field("Allowed to force push:");
      const label=tag("label",fieldset,null,"settings-inline");
      force=tag("input",label);force.type="checkbox";force.setAttribute("aria-label","Allowed to force push");
      label.append("Allow all users with push access to force push.");
    }
    const actions=tag("div",form,null,"settings-actions");
    const protect=button(actions,"Protect",null,branch?"protect-button":"protect-tag-button");
    protect.type="submit";protect.classList.add("settings-primary");protect.disabled=true;
    button(actions,"Cancel",onCancel);
    form.onsubmit = event => {
      event.preventDefault();
      act(protect,async()=>{
        const data=branch?{name:values.name, merge_access_level:values.merge, push_access_level:values.push, allow_force_push:force.checked}:{name:values.name,create_access_level:values.create};
        await submit(projectApi + (branch?"/protected_branches":"/protected_tags"),"POST",data);
        await onDone(values.name);
      });
    };
    return form;
  }
  function panel(parent, heading, count, action, testid, onClick) {
    const box=tag("div",parent,null,"settings-panel");
    const top=tag("div",box,null,"settings-panel-top");
    const title=tag("strong",top,heading);
    if (count !== null) tag("small",title,"  " + count);
    if (action) button(top,action,onClick,testid);
    return tag("div",box,null,"settings-panel-content");
  }
  function table(root, columns) {
    const region=tag("div",root,null,"settings-table-scroll");
    const table=tag("table",region);const header=tag("tr",tag("thead",table));
    columns.forEach(label=>tag("th",header,label));
    return tag("tbody",table);
  }
  function badge(parent,label,variant) {return tag("span",parent,label,"settings-badge "+(variant||""));}
  function listed(body, branch) {
    const rules=branch?branches:tags, kind=branch?"branches":"tags";
    if (branch) {
      const info=tag("p",body,null,"settings-info");info.append("Protected branches is moving to ");
      link(info,"Branch rules","#branch-rules");info.append(". You can now manage branch protections, approval rules, and status checks in one place.");
      more(info,"How do I use branch rules?",rulesDoc);
      const warning=tag("p",body,null,"settings-warning");
      warning.append("Giving merge rights to a protected branch also gives elevated permissions for certain CI/CD features.");
      more(warning,"What are the security implications?",branchDoc);tag("br",warning);
      warning.append("Control access to protected variables and runners in merge request pipelines");
      more(warning,"Learn more.",branchDoc);
    } else {
      const intro=tag("p",body,"By default, protected tags restrict who can modify the tag.");
      more(intro,"Learn more.",tagDoc);
    }
    let editor;
    const content=panel(body,branch?"Protected branches":"Protected tags",rules.length,branch?"Add protected branch":"Add tag",branch?"add-protected-branch-button":null,()=>{
      if (editor) {editor.remove();editor=null;return;}
      editor=form(content,branch,()=>{editor.remove();editor=null;},async()=>{await refresh();});
      content.prepend(editor);editor.scrollIntoView({block:"nearest"});
    });
    if(!rules.length){tag("p",content,branch?"No branches are protected.":"No tags are protected.","settings-empty");return;}
    const rows=table(content,branch?["Branch","Allowed to merge","Allowed to push and merge","Allowed to force push",""]:["Tag","Allowed to create",""]);
    for(const rule of rules) {
      const row=tag("tr",rows), name=tag("td",row);tag("code",name,rule.name);
      if(branch && rule.name===project.default_branch) badge(name,"default","settings-default");
      if(branch) {
        for(const key of ["merge","push"]) rolePicker(tag("td",row),key,currentLevel(rule,key),v=>updateBranch(rule.name,key+"_access_level",v).catch(failure));
        const force=tag("input",tag("td",row));force.type="checkbox";force.role="switch";force.checked=rule.allow_force_push;
        force.setAttribute("aria-label","Toggle allowed to force push");
        force.onchange=()=>act(force,()=>updateBranch(rule.name,"allow_force_push",force.checked));
      } else tag("td",row,roles.get(currentLevel(rule,"create")));
      const remove=button(tag("td",row),"Unprotect",()=>removal(kind,rule,refresh));remove.classList.add("settings-danger");
    }
  }
  function branchRules(body) {
    const intro=tag("p",body,"Edit branch protections, approval rules, and status checks from a single page.","settings-info");
    more(intro,"How do I use branch rules?",rulesDoc);
    let editor;
    const list=panel(body,"Branch rules",null,"Add branch rule",null,()=>{
      if(editor) {editor.remove();editor=null;return;}
      editor=form(list,true,()=>{editor.remove();editor=null;},async name=>location.assign(detailsPath(name)));
      list.prepend(editor);
    });
    if(!branches.length)tag("p",list,"No branch rules.","settings-empty");
    for (const rule of branches) {
      const row=tag("div",list,null,"settings-rule");
      const heading=tag("div",row,null,"settings-rule-heading");
      heading.dataset.testid="branch-content";heading.dataset.qaBranchName=rule.name;
      const name=tag("div",heading);
      tag("code",name,rule.name);
      if(rule.name===project.default_branch)badge(name,"default","settings-default");
      badge(name,"protected");
      const view=link(heading,"View details",detailsPath(rule.name));view.dataset.testid="details-button";
      const summary=tag("ul",row);
      if(rule.allow_force_push)tag("li",summary,"Allowed to force push");
      tag("li",summary,"Allowed to merge: "+roles.get(currentLevel(rule,"merge")));
      tag("li",summary,"Allowed to push and merge: "+roles.get(currentLevel(rule,"push")));
    }
  }
  function branchDefaults(body) {
    const row = tag("div", body, null, "settings-field");
    tag("strong", row, "Default branch");
    let selected = project.default_branch;
    namePicker(row, true, next => {
      selected = next;
      save.disabled = next === project.default_branch;
    }, project.default_branch || "Select a branch");
    const save = button(row, "Save changes", () => act(save, async () => {
      const branch = selected;
      await submit(projectApi, "PUT", {default_branch:branch});
      project.default_branch = branch;
      await refresh();
    }));
    save.classList.add("settings-primary");
    save.disabled = true;
  }
  const sections = [
    ["branch-defaults-settings","branch-defaults-settings-content","Branch defaults","Select the default branch for this project.",null,branchDefaults],
    ["branch-rules","branch-rules-content","Branch rules","Define rules for who can push, merge, and the required approvals for each branch.",["Leave feedback.","https://gitlab.com/gitlab-org/gitlab/-/issues/388149"],branchRules],
    ["js-protected-branches-settings","protected-branches-settings-content","Protected branches","Keep stable branches secure and force developers to use merge requests.",["What are protected branches?",branchDoc],body=>listed(body,true)],
    ["js-protected-tags-settings","protected-tag-settings-content","Protected tags","Limit access to creating and updating tags.",["What are protected tags?",tagDoc],body=>listed(body,false)],
  ];
  const open = new Set();
  function applyHash() {
    const section = document.getElementById(location.hash.slice(1));
    if(!section || !page.contains(section))return;
    if(!open.has(section.id)) section.querySelector(".settings-toggle")?.click();
    section.scrollIntoView({block:"start"});
  }
  function overview() {
    const search = tag("input",page,null,"settings-search");search.type="search";search.placeholder="Search page";search.setAttribute("aria-label","Search page");
    const elements = [];
    for(const [id,testid,title,desc,doc,fill] of sections) {
      const section = tag("section",page,null,"settings-section");section.id=id;section.dataset.testid=testid;
      const head=tag("div",section,null,"settings-section-head");
      const toggle=button(head,"",null);toggle.classList.add("settings-toggle");
      const label=tag("span",toggle,null,"settings-sr-only");icon(toggle,"chevron-right");
      const headings=tag("div",head);
      const display=tag("h2",headings,title);display.onclick=()=>toggle.click();
      const subtitle=tag("p",headings,desc);
      if(doc)more(subtitle,doc[0],doc[1]);
      const body=tag("div",section,null,"settings-section-body");
      body.id=id+"-body";toggle.setAttribute("aria-controls",body.id);
      function state(expanded) {
        body.hidden=!expanded;
        label.textContent=expanded?"Collapse":"Expand";toggle.setAttribute("aria-label",label.textContent);
        toggle.setAttribute("aria-expanded",String(expanded));
        if (expanded) {open.add(id);if(!body.childElementCount)fill(body);}
        else open.delete(id);
      }
      toggle.onclick=()=>state(!open.has(id));
      state(open.has(id));
      elements.push([section,(title+" "+desc).toLowerCase()]);
    }
    search.oninput=()=>elements.forEach(([element,text])=>element.hidden=!text.includes(search.value.trim().toLowerCase()));
    if(location.hash)requestAnimationFrame(applyHash);
  }
  function detail() {
    const rule=branches.find(item=>item.name===selected);
    if (!rule) {const p=tag("p",page,"Branch rule could not be found.");more(p,"Branch rules",settingsUrl+"#branch-rules");return;}
    const header=tag("div",page,null,"settings-detail-heading");
    tag("h1",header,"Branch rule details");
    const remove=button(header,"Delete rule",()=>removal("branches",rule,()=>location.assign(settingsUrl+"#branch-rules")));
    remove.classList.add("settings-danger");
    const target=tag("section",page,null,"settings-detail-section");tag("h2",target,"Rule target");
    const targetRow=panel(target,"Branch name or pattern",null);tag("code",targetRow,rule.name,"settings-rule");
    const section=tag("section",page,null,"settings-detail-section");tag("h2",section,"Protect branch");
    more(tag("p",section,"Keep stable branches secure and force developers to use merge requests."),"What are protected branches?",branchDoc);
    for(const [key,title] of [["merge","Allowed to merge"],["push","Allowed to push and merge"]]) {
      const box=tag("div",section,null,"settings-detail-rule");box.dataset.testid="allowed-to-"+key+"-content";
      const value=currentLevel(rule,key);
      const content=panel(box,title,1,"Edit",null,()=>{
        if(content.querySelector(".settings-dropdown"))return;
        const widget=rolePicker(content,key,value,next=>updateBranch(rule.name,key+"_access_level",next).catch(failure));
        widget.toggle.click();
      });
      const role=badge(content,roles.get(value));role.dataset.testid="access-level";role.dataset.qaRole=roles.get(value);
    }
    const force=tag("label",section,null,"settings-force");force.dataset.testid="force-push-content";
    const toggle=tag("input",force);toggle.type="checkbox";toggle.role="switch";toggle.checked=rule.allow_force_push;
    force.append(" Allow force push");toggle.onchange=()=>act(toggle,()=>updateBranch(rule.name,"allow_force_push",toggle.checked));
  }
  async function refresh() {
    await reload();
    page.replaceChildren();
    if(details)detail();else overview();
  }
  window.addEventListener("hashchange",applyHash);
  await refresh();
}
