"use strict";

function dashboardRoute() {
  const path = location.pathname;
  if (["/dashboard/issues","/dashboard/work_items"].includes(path) && typeof dashboardWorkItems === "function") return dashboardWorkItems;
  const personalViews = {
    "/dashboard/todos": "todos", "/dashboard/merge_requests": "assigned-merge-requests",
    "/dashboard/issues": "assigned-issues", "/dashboard/work_items": "assigned-issues"
  };
  if (personalViews[path]) {
    params.set("view", personalViews[path]);
    return personal;
  }
  if ((path === "/" && !params.has("view") && !params.has("profile") && !params.has("group") && !params.has("namespace")) || path === "/dashboard/home") return dashboard.home;
  if (path === "/explore" || path === "/dashboard" || path === "/dashboard/projects" || path.startsWith("/dashboard/projects/") ||
      path === "/explore/projects" || path.startsWith("/explore/projects/")) return dashboard.projects;
  if (path === "/projects/new") return dashboard.newProject;
  if (path === "/dashboard/groups" || path.startsWith("/dashboard/groups/") || path === "/explore/groups" || path.startsWith("/explore/groups/")) return dashboard.groups;
  if (path === "/groups/new") return dashboard.newGroup;
  if (path.startsWith("/groups/")) {
    const route = path.match(/^\/groups\/(.+?)\/-\/(boards|issues|work_items|labels|milestones|merge_requests)(?:\/(\d+))?$/);
    if (route) {
      const group = route[1].split("/").map(decodeURIComponent).join("/");
      if (route[2]==="boards") return () => issueBoards(true);
      if (route[2]==="issues" || route[2]==="work_items") return () => dashboardWorkItems(group);
      if (route[2]==="merge_requests") return () => groupReviews(group);
      return () => groupPlanningMetadata(group,route[2],route[3]);
    }
    params.set("group", path.slice("/groups/".length).split("/").map(decodeURIComponent).join("/"));
    return dashboard.groupDetail;
  }
  if (path === "/dashboard/activity") return dashboard.activity;
  return null;
}

const dashboard = (() => {
  const navigationHistory = window.history;
  const projectTabs = {
    contributed: ["Contributed", "You haven't contributed to any projects yet.", "Projects where you contribute code, create issues or epics, or participate in discussions will appear here."],
    starred: ["Starred", "You haven't starred any projects yet.", "Visit a project and select the star icon to save projects you want to find later."],
    personal: ["Personal", "You don't have any personal projects yet."],
    member: ["Member", "You aren't a member of any projects yet."],
    inactive: ["Inactive", "You don't have any inactive projects.", "Projects that are archived or pending deletion will appear here."]
  };
  const roleNames = { 10: "Guest", 20: "Reporter", 30: "Developer", 40: "Maintainer", 50: "Owner" };
  const sorts = { name: "Name", created: "Created date", latest_activity: "Updated date", stars: "Stars" };
  function element(tag, parent, text = "", className = "") {
    const e = document.createElement(tag);
    if (className) e.className = className;
    if (text) e.textContent = text;
    parent.append(e);
    return e;
  }
  function anchor(parent, label, href, className) {
    const a = element("a", parent, label, className);
    a.href = href;
    return a;
  }
  function button(parent, label, fn, className = "dash-button") {
    const b = element("button", parent, label, className);
    b.type = "button";
    b.addEventListener("click", fn);
    return b;
  }
  function icon(parent, name) {
    const svg = document.createElementNS("http://www.w3.org/2000/svg", "svg");
    const use = document.createElementNS(svg.namespaceURI, "use");
    svg.setAttribute("viewBox", "0 0 16 16");
    svg.setAttribute("aria-hidden", "true");
    svg.setAttribute("class", "dash-icon");
    use.setAttribute("href", "/assets/shell/icons.svg#" + name);
    svg.append(use);
    parent.append(svg);
  }
  function testId(el, id) { el.dataset.testid = id; return el; }
  function start(title, kind) {
    const root = byId("dashboard");
    root.hidden = false;
    root.replaceChildren();
    root.className = "dash-" + kind;
    document.title = title + " · GitLab";
    return root;
  }
  function heading(root, title) {
    const row = element("div", root, "", "dash-heading");
    testId(element("h1", row, title), "page-heading");
    return testId(element("div", row, "", "dash-actions"), "page-heading-actions");
  }
  function replaceQuery(changes) {
    const url = new URL(location.href);
    for (const [key, value] of Object.entries(changes)) {
      if (value === null || value === "") url.searchParams.delete(key); else url.searchParams.set(key, value);
    }
    return url.pathname + url.search;
  }
  function tabLink(bar, label, url, active, count) {
    const a = testId(anchor(bar, label, url), "projects-dashboard-tab-title");
    if (active) a.setAttribute("aria-current", "page");
    if (count !== undefined) testId(element("span", a, String(count), "dash-count"), "tab-counter-badge");
  }
  function projectRow(parent, item) {
    const row = testId(element("li", parent, "", "dash-project"), "projects-list-item-" + item.id);
    const url = "/" + item.path.split("/").map(encodeURIComponent).join("/");
    const avatar = element("span", row, Array.from(item.namespace)[0]?.toUpperCase() || "#", "dash-project-avatar");
    avatar.setAttribute("aria-hidden", "true");
    avatar.dataset.color = item.id % 6;
    const details = testId(element("div", row, "", "dash-project-info"), "project-content");
    const top = element("div", details, "", "dash-project-title");
    anchor(top, item.namespace + " / " + item.name, url);
    const vis = element("span", top);
    vis.title = {public:"Public",internal:"Internal",private:"Private"}[item.visibility];
    icon(vis, {public:"earth",internal:"shield",private:"lock"}[item.visibility]);
    if (roleNames[item.access_level]) testId(element("span", top, roleNames[item.access_level], "dash-role"), "user-access-role");
    if (item.description) testId(element("div", details, item.description, "dash-description"), "description-html");
    const stats = element("div", row, "", "dash-stats");
    for (const [id, symbol, title, value, path] of [
      ["stars-btn", "star-o", "Stars", item.star_count, url],
      ["forks-btn", "fork", "Forks", item.forks_count, url+"?view=forks"],
      ["mrs-btn", "merge-request", "Merge requests", item.mr_count, url+"/-/merge_requests"],
      ["issues-btn", "work-item-issue", "Issues", item.issue_count, url+"/-/work_items"]
    ]) {
      const a = testId(anchor(stats, "", path), id); a.title = title;
      a.setAttribute("aria-label", title + ": " + value);
      icon(a, symbol); a.append(" " + value);
    }
    const date = element("time", stats, "Created " + ago(item.created_at));
    date.dateTime = item.created_at;
    date.title = new Date(item.created_at).toLocaleString();
    const menu = element("details", row, "", "dash-menu");
    icon(element("summary", menu), "ellipsis_v");
    menu.querySelector("summary").setAttribute("aria-label", "Actions");
    const actions = element("div", menu, "", "dash-menu-list");
    button(actions, item.starred ? "Unstar project" : "Star project", () => run(async () => {
      await sendJson("/api/v4/projects/"+item.id+"/"+(item.starred ? "unstar" : "star"), undefined);
      await projects();
    }));
  }
  function ago(value) {
    const seconds = Math.max(0, (Date.now() - Date.parse(value)) / 1000);
    for (const [unit, threshold] of [["year",31536000],["month",2592000],["day",86400],["hour",3600],["minute",60]]) {
      if (seconds >= threshold) {
        const n = Math.floor(seconds / threshold);
        return n + " " + unit + (n === 1 ? "" : "s") + " ago";
      }
    }
    return "just now";
  }
  function readStored(key, fallback) {
    try { const value = localStorage.getItem(key); return value === null ? fallback : JSON.parse(value); }
    catch { return fallback; }
  }
  function save(key, value) { try { localStorage.setItem(key, JSON.stringify(value)); } catch { /* Storage is optional. */ } }
  function pager(parent, page, total) {
    if (total <= 20) return;
    const pages = Math.ceil(total/20);
    const nav = element("div", parent, "", "dash-pagination");
    if (page > 1) anchor(nav, "Previous", replaceQuery({page:page-1}), "dash-button");
    element("span", nav, page + " of " + pages);
    if (page < pages) anchor(nav, "Next", replaceQuery({page:page+1}), "dash-button");
  }
  function searchBar(root, query, currentSort, userId, groups = false) {
    const searchParam=groups?"filter":"name";
    const fields=groups?{name:"Name",created:"Created date",updated:"Updated date"}:sorts;
    const toolbar = element("form", root, "", "dash-searchbar");
    const search = testId(element("div", toolbar, "", "dash-search"), "filtered-search-input");
    const history = element("details", search, "", "dash-menu dash-history");
    const summary = element("summary", history); summary.setAttribute("aria-label","Toggle search history");
    icon(summary,"history"); icon(summary,"chevron-down");
    const historyList = element("div", history, "", "dash-menu-list");
    const key = "forge:dashboard:search:" + searchParam + ":" + userId;
    const oldTerms = readStored(key, []);
    if (!oldTerms.length) element("p", historyList, "No recent searches");
    for (const term of oldTerms) button(historyList, term, () => { input.value=term; toolbar.requestSubmit(); });
    const input = testId(element("input", search), "filtered-search-term-input");
    input.type="search"; input.setAttribute("aria-label","Search"); input.placeholder=groups?"Search":"Search or filter results…"; input.value=query;
    input.addEventListener("focus",()=>{input.dataset.testid="filtered-search-token-segment-input";});
    input.addEventListener("blur",()=>{input.dataset.testid="filtered-search-term-input";});
    if (query) {
      const clear = testId(button(search,"",()=>{location.href=replaceQuery({[searchParam]:null,page:null});}),"filtered-search-clear-button");
      clear.setAttribute("aria-label","Clear search");icon(clear,"close");
    }
    const submit = testId(element("button", search), "search-button"); submit.type="submit"; submit.setAttribute("aria-label","Search"); icon(submit,"search");
    toolbar.onsubmit = event => {
      event.preventDefault(); const term = input.value.trim();
      if (term) save(key, [term, ...oldTerms.filter(x=>x!==term)].slice(0,10));
      location.href = replaceQuery({[searchParam]:term,page:null});
    };
    const [field, direction] = currentSort.split(/_(?=asc$|desc$)/);
    const sort = testId(element("details", toolbar, "", "dash-menu"), "groups-projects-sort");
    const current = element("summary", sort, fields[field]);
    current.title="Sort by"; icon(current,"chevron-down");
    const options = element("div", sort, "", "dash-menu-list");
    element("strong", options, "Sort by");
    for (const [value,label] of Object.entries(fields)) {
      anchor(options, label, replaceQuery({sort:value+"_"+(value==="name"?"asc":"desc"),page:null}));
    }
    const reverse = anchor(toolbar, "", replaceQuery({sort:field+"_"+(direction==="asc"?"desc":"asc"),page:null}), "dash-button dash-sort-dir");
    reverse.setAttribute("aria-label", direction==="asc" ? "Sort descending" : "Sort ascending");
    icon(reverse,direction==="asc"?"sort-lowest":"sort-highest");
  }
  async function projects() {
    const explore = location.pathname === "/explore" || location.pathname.startsWith("/explore/");
    const tab = location.pathname.split("/")[3] || (explore ? "active" : "contributed");
    if (explore && !location.pathname.endsWith("/"+tab)) navigationHistory.replaceState(null, "", "/explore/projects/"+tab+location.search);
    const p = new URLSearchParams(location.search);
    const sort = p.get("sort") || (explore ? "created_desc" : "name_asc");
    p.set("tab", explore?"explore-"+tab:tab); p.set("sort",sort);
    const result = await json("/api/dashboard/projects?"+p);
    const title = explore ? "Explore projects" : "Projects";
    const root = start(title, "index");
    if (!explore && tab==="contributed" && !result.has_membership) {
      welcome(root,result.viewer);
      return;
    }
    const actions = heading(root, title);
    if (!explore) anchor(actions,"Explore projects","/explore/projects","dash-button");
    if (result.viewer) testId(anchor(actions,"New project","/projects/new","dash-button dash-primary"),"new-project-button");
    const bar = element("div",root,"","dash-tabs");
    bar.setAttribute("aria-label", title);
    for (const [name,[label]] of Object.entries(explore?{active:["Active"],inactive:["Inactive"]}:projectTabs)) {
      tabLink(bar,label,(explore?"/explore/projects/":"/dashboard/projects/")+name+location.search, name===tab, explore?undefined:result.counts[name]);
    }
    const panel = element("div",root,"","dash-project-panel");
    searchBar(panel, p.get("name") || "",sort,result.viewer || "anonymous");
    if (result.items.length) {
      const list = element("ul",panel,"","dash-list");
      for (const item of result.items) projectRow(list,item);
    } else {
      const empty = element("div",panel,"","dash-empty");
      const img=element("img",empty); img.src="/assets/dashboard/empty-projects-md.svg"; img.alt=""; img.width=144; img.height=144;
      const filtered = ["name","min_access_level","namespace_path","visibility_level"].some(key => p.get(key));
      const [,message,description] = projectTabs[tab] || [];
      element("h2",empty,filtered ? "No results found" : message || "No projects found");
      if (filtered || description) element("p",empty,filtered?"Try adjusting your search or filters.":description);
    }
    pager(panel,Number(p.get("page") || 1),result.total);
  }
  function welcome(root, username) {
    const box=element("div",root,"","dash-welcome");
    testId(element("h1",box,"Welcome to GitLab, "+username+"!"),"welcome-title-content");
    element("p",box,"Ready to get started with GitLab? Follow these steps to get familiar with us:");
    const cards=element("div",box,"","dash-welcome-grid");
    for (const [title,description,symbol,url] of [
      ["Create a project","Projects are where you store your code, access issues, wiki, and other features of GitLab.","project","/projects/new"],
      ["Explore public projects","Public projects are an easy way to allow everyone to have read-only access.","earth","/explore/projects"],
      ["Create a group","Groups are the best way to manage projects and members.","group","/groups/new"],
      ["Learn more about GitLab","Take a look at the documentation to discover all of GitLab’s capabilities.","bulb","https://docs.gitlab.com/"]
    ]) {
      const card=element("div",cards,"","dash-welcome-card");
      const a=anchor(card,"",url);icon(a,symbol);a.append(title);icon(a,"arrow-right");
      if (url==="/projects/new") testId(a,"new-project-button");
      element("p",card,description);
    }
  }
  function widget(parent, title, id) {
    const w = testId(element("section",parent,"","dash-widget"),id);
    element("h2",w,title);
    return w;
  }
  function widgetTabs(parent, options, onSelect, selectedKey = options[0][0]) {
    const bar = element("div",parent,"","dash-tabs dash-widget-tabs");
    bar.setAttribute("role","tablist");
    const panel = element("div",parent,"","dash-tab-content");
    panel.setAttribute("role","tabpanel");
    function select(key) {
      for (const b of bar.children) {
        b.setAttribute("aria-selected",String(b.dataset.key === key)); b.tabIndex=b.dataset.key===key?0:-1;
      }
      panel.replaceChildren();
      run(() => onSelect(key,panel));
    }
    for (const [key,title,count] of options) {
      const b = button(bar,title,()=>select(key),"dash-tab");
      b.dataset.key=key; b.setAttribute("role","tab");
      b.onkeydown = event => {
        if (!["ArrowLeft","ArrowRight","Home","End"].includes(event.key)) return;
        event.preventDefault();
        const index = options.findIndex(([value])=>value===key);
        const next = event.key==="Home"?0:event.key==="End"?options.length-1:
          (index+(event.key==="ArrowLeft"?-1:1)+options.length)%options.length;
        bar.children[next].focus(); select(options[next][0]);
      };
      if (count !== undefined) testId(element("span",b,String(count),"dash-count"),"tab-count");
    }
    select(selectedKey);
    return panel;
  }
  function emptyLine(parent, message, asset, prefix) {
    const box = element("div",parent,"", "dash-empty-line");
    if (asset) {
      const img=element("img",box);img.src="/assets/dashboard/"+asset+".svg";img.alt="";img.width=64;img.height=64;
    }
    const p=element("p",box);
    if (prefix) {element("strong",p,prefix);p.append(" ");}
    p.append(message);
  }
  async function todos(parent) {
    const w=widget(parent,"Items that need your attention","homepage-todos-widget");
    const options=[["","All"],["review_requested","Review requested"],["assigned","Assigned"],["build_failed","Build failed"],["unmergeable","Unmergeable"],["review_submitted","Review submitted"]];
    async function refreshCounts() {
      const counts=await json("/api/dashboard/todo-counts");
      for (const [key] of options.slice(1)) {
        const tab=w.querySelector(`[role="tab"][data-key="${key}"]`);
        const value=key==="review_submitted" ? ["review_submitted","review_approved","review_changes_requested"]
          .reduce((sum,action)=>sum+(counts[action]||0),0) : counts[key]||0;
        const badge=tab.querySelector(".dash-count") || testId(element("span",tab,"","dash-count"),"tab-count");
        badge.textContent=value>5?"5+":String(value);
        badge.setAttribute("aria-label",value>5?"More than 5 to-do items":`${value} to-do item${value===1?"":"s"}`);
      }
    }
    widgetTabs(w,options,async (key,panel)=>{
      const active = Symbol(); panel.dashboardRequest = active;
      const list = await json("/api/v4/todos?state=pending&per_page=5"+(key?"&action="+key:""));
      if (panel.dashboardRequest !== active) return;
      if (!list.length) {
        if (key) emptyLine(panel,"Sorry, your filter produced no results","search-sm");
        else emptyLine(panel,"All your to-do items are done.","status-success-sm","Good job!");
        return;
      }
      for (const item of list) {
        const line = element("div",panel,"","dash-todo-row");
        anchor(line,item.target.title,item.target.web_url);
        element("small",line,item.project.path_with_namespace);
        button(line,"Mark as done",()=>run(async ()=>{
          await sendJson("/api/v4/todos/"+item.id+"/mark_as_done",undefined);
          w.querySelector('[aria-selected="true"]').click();
          await refreshCounts();
        }));
      }
    });
    anchor(w,"All to-do items","/dashboard/todos","dash-footer-link");
    await refreshCounts();
  }
  const activityFilters = {your_activity:"Your activity",your_projects:"Your projects",starred:"Starred projects",followed:"Followed users"};
  function activityList(parent, rows) {
    if (!rows.length) {
      testId(element("p",parent,"Start creating merge requests, pushing code, commenting in issues, and doing other work to view a feed of your activity here.","dash-empty-message"),"empty-state");
      return;
    }
    const list = element("ul",parent,"","dash-list dash-feed");
    for (const item of rows) {
      const li=element("li",list);
      element("strong",li,item.actor); li.append(" "+item.action+" ");
      const project="/"+item.path.split("/").map(encodeURIComponent).join("/");
      anchor(li,item.title,project+(item.item_path||"")); li.append(" in "); anchor(li,item.path,project);
      element("small",li,ago(item.created_at));
    }
  }
  async function feed(parent, full) {
    const w = full ? parent : widget(parent,"Follow the latest updates","homepage-activity-widget");
    const top = element("div",w,"","dash-feed-controls");
    const select = element("select",top); select.setAttribute("aria-label","Activity filter");
    const initial = params.get("filter") || "your_activity";
    for (const [key,title] of Object.entries(activityFilters)) {
      const option = element("option",select,title);option.value=key;option.selected=key===initial;
    }
    const body=element("div",w); let request=0;
    async function load() {
      const id=++request;
      const page=full?Math.max(1,Number(params.get("page")||1)):1;
      const rows=await json("/api/dashboard/activity?"+new URLSearchParams({filter:select.value,page}));
      if (request!==id) return;
      body.replaceChildren(); activityList(body,full?rows:rows.slice(0,5));
      if (full) {
        const bar=element("div",body,"","dash-pagination");
        if (page>1) anchor(bar,"Previous",replaceQuery({page:page-1}));
        if (rows.length===20) anchor(bar,"Next",replaceQuery({page:page+1}));
      }
    }
    select.onchange=()=>{ if (full) location.href=replaceQuery({filter:select.value,page:null}); else run(load); };
    if (!full) anchor(w,"All activity","/dashboard/activity","dash-footer-link");
    await load();
  }
  async function activity() { const root=start("Activity","activity");heading(root,"Activity");await feed(root,true); }
  function locally(parent,user) {
    const key="forge:homepage:hide-local:"+user.id;
    if (readStored(key,false)) return;
    const w=widget(parent,"Use GitLab locally","homepage-use-gitlab-locally-widget");
    const close=button(w,"",()=>{save(key,true);w.remove();},"dash-remove");
    close.setAttribute("aria-label","Remove Use GitLab locally widget");icon(close,"close");
    for (const [name,description,links] of [
      ["Install a GitLab extension in your IDE","Manage your projects and use GitLab Duo directly in your editor.",[["VS Code","https://docs.gitlab.com/editor_extensions/visual_studio_code/setup/"],["JetBrains","https://docs.gitlab.com/editor_extensions/jetbrains_ide/setup/"]]],
      ["Install the GitLab CLI","Manage your projects and use GitLab Duo in your terminal.",[["GitLab CLI","https://gitlab.com/gitlab-org/cli#installation"]]]
    ]) {
      const d=element("details",w,"","dash-local-option");element("summary",d,name);
      element("p",d,description);
      for (const [title,url] of links) anchor(d,title,url);
    }
  }
  async function myReviews(parent) {
    const w=widget(parent,"Merge requests","homepage-merge-requests-widget");
    const sections=await json("/api/dashboard/home-merge-requests");
    widgetTabs(w,[["assigned","Assigned to you",sections.assigned?.count||0],["review","Review requested",sections.review?.count||0]],(key,panel)=>{
      const rows=sections[key]?.items||[];
      if (!rows.length) {
        testId(element("p",panel,key==="review"?"No merge requests to review.":"No merge requests assigned to you.","dash-empty-message"),"empty-state");
        return;
      }
      function show(expanded) {
        panel.replaceChildren();
        const list=testId(element("ul",panel,"","dash-list dash-home-reviews"),key==="review"?"review-requested-list":"assigned-list");
        for (const item of rows.slice(0,expanded?8:4)) {
          const row=element("li",list);
          element("small",row,item.project+(key==="review"?" · "+item.author:""));
          anchor(row,item.title,"/"+item.path.split("/").map(encodeURIComponent).join("/"));
          const at=element("time",row,"Updated "+new Date(item.updated_at).toLocaleString(undefined,{dateStyle:"medium",timeStyle:"short"}));
          at.dateTime=item.updated_at;
        }
        if (rows.length>4) testId(button(panel,expanded?"Show less":"Show more",()=>show(!expanded),"dash-more-reviews"),"toggle-button");
      }
      show(false);
    });
    anchor(w,"All merge requests","/dashboard/merge_requests","dash-footer-link");
  }
  function recordView(kind,projectId,targetNumber) {
    // Browsing remains usable for signed-out visitors and if recent history is unavailable.
    const guest = document.body.dataset.repositoryGuest === "true" ||
      new URLSearchParams(document.querySelector('meta[name="repository-location"]')?.content).has("guest");
    if (!guest && Number.isSafeInteger(projectId) && Number.isSafeInteger(targetNumber)) {
      requestApi("/api/dashboard/recent", {method:"POST",headers:{"Content-Type":"application/json"},
        body:JSON.stringify({kind,project_id:projectId,target_number:targetNumber})}).catch(()=>{});
    }
  }
  async function quickAccess(parent,user) {
    const w=widget(parent,"Quick access","homepage-quick-access-widget");
    const key="forge:homepage:quick-access:"+user.id;
    const pref=readStored(key,"recent");
    const panel=widgetTabs(w,[["recent","Recently viewed"],["projects","Projects"]],async (mode,body)=>{
      save(key,mode);
      if (mode==="recent") {
        const items=await json("/api/dashboard/recent");
        if (readStored(key,"recent")!==mode) return;
        if (!items.length) element("p",body,"Work items, merge requests, and wiki pages you visit will appear here.","dash-empty-message");
        for (const item of items) {
          const path="/"+item.project_path.split("/").map(encodeURIComponent).join("/")+
            item.suffix.split("/").map(encodeURIComponent).join("/");
          const row=anchor(element("div",body,"","dash-quick-project"),"",path);
          icon(row,{issue:"work-item-issue",review:"merge-request",wiki:"book"}[item.kind]);
          row.append(" "+item.title);
        }
      } else {
        const result=await json("/api/dashboard/projects?tab=member&sort=latest_activity_desc");
        if (readStored(key,"recent")!==mode) return;
        if (!result.items.length) element("p",body,"No projects match your selected display options.","dash-empty-message");
        for (const item of result.items.slice(0,5)) anchor(element("div",body,"","dash-quick-project"),item.namespace+" / "+item.name,"/"+item.path);
      }
    },pref==="projects"?"projects":"recent");
    panel.previousElementSibling.classList.add("dash-segmented");
  }
  let emojiCatalog;
  async function statusJson(path, options) {
    const response=await fetch(path,{cache:"no-store",...options});
    if (!response.ok) throw new Error(`HTTP ${response.status} · ${(await response.text()).slice(0,160)}`);
    return response.json();
  }
  function loadEmoji() {
    if (!emojiCatalog) emojiCatalog = statusJson("/-/emojis/4/emojis.json").catch(error=>{emojiCatalog=null;throw error;});
    return emojiCatalog;
  }
  async function statusEmoji(name) {
    if (name === "speech_balloon") return "💬";
    const all = await loadEmoji();
    return all.find(emoji => emoji.n === name.replace(/^:|:$/g,""))?.e || "💬";
  }
  async function applyStatus(button, status) {
    button.querySelector(".dash-status-badge")?.remove();
    const label=status.message || (status.availability==="busy"?"Busy":"Set status");
    button.title=label;
    button.setAttribute("aria-label",label);
    if (status.emoji) {
      const emoji=await statusEmoji(status.emoji);
      const badge=testId(element("span",button,"","dash-status-badge"),"status-emoji-badge");
      badge.textContent=emoji;
    }
  }
  async function statusFields(form, status, reportError, inline = false) {
    form.classList.add("dash-status-controls");
    const group=element("div",form,"","dash-status-message");
    const emojiButton=button(group,"",()=>toggleEmoji().catch(reportError),"dash-status-emoji");
    emojiButton.setAttribute("aria-label","Choose emoji");
    const input=element("input",group);input.id="status-message-field";input.type="text";
    input.placeholder="What's your status?";input.setAttribute("aria-label","Status message");input.value=status.message||"";
    const remaining=element("p",form,"","dash-status-remaining");
    const picker=element("section",form,"","dash-status-picker");picker.hidden=true;
    const search=element("input",picker);search.type="search";search.placeholder="Search emoji";search.setAttribute("aria-label",search.placeholder);
    const choices=element("div",picker,"","dash-emoji-options");
    let selected=status.emoji||"";
    let catalog;
    if (inline) {
      button(group, "Clear status", () => {
        selected = "";
        emojiButton.textContent = "☺";
        input.value = "";
        picker.hidden = true;
        validate();
        input.focus();
      }, "dash-status-button");
    }
    function drawEmoji() {
      const term=search.value.trim().toLowerCase();
      choices.replaceChildren();
      for (const emoji of catalog.filter(e=>!term || e.n.includes(term) || e.d.toLowerCase().includes(term)).slice(0,75)) {
        const b=button(choices,emoji.e,()=>{selected=emoji.n;emojiButton.textContent=emoji.e;picker.hidden=true;input.focus();},"dash-emoji-choice");
        b.title=emoji.n;b.setAttribute("aria-label",emoji.n);
      }
    }
    async function toggleEmoji() {
      picker.hidden=!picker.hidden;
      if (!picker.hidden) {catalog=await loadEmoji();drawEmoji();search.focus();}
    }
    search.oninput=drawEmoji;
    emojiButton.textContent=selected?await statusEmoji(selected):"☺";
    const label=element("label",form,"","dash-status-busy");
    const busy=testId(element("input",label),"user-availability-checkbox");busy.type="checkbox";busy.checked=status.availability==="busy";
    label.append(" Set yourself as busy");element("small",label,"Displays that you are busy or not able to respond");
    const ttl=element("label",form,"Clear status after","dash-status-ttl");
    const clear=testId(element("select",ttl),"clear-status-at-dropdown");
    if (status.clear_status_at) {
      const option=element("option",clear,new Date(status.clear_status_at).toLocaleString()); option.value="unchanged";
    }
    for (const [name,value] of [["Never",""],["30 minutes","30_minutes"],["3 hours","3_hours"],["8 hours","8_hours"],["1 day","1_day"],["3 days","3_days"],["7 days","7_days"],["30 days","30_days"]]) {
      const option=element("option",clear,name);option.value=value;
    }
    let changedExpiry = false;
    clear.addEventListener("change", () => { changedExpiry = true; });
    function values() {
      const fields = {emoji:selected,message:input.value,availability:busy.checked?"busy":"not_set"};
      if ((!inline || changedExpiry) && clear.value!=="unchanged") fields.clear_status_after=clear.value;
      return fields;
    }
    function validate() {
      const count=100-Array.from(input.value).length;
      remaining.textContent=Math.abs(count)+" character"+(Math.abs(count)===1?"":"s")+(count<0?" over limit.":" remaining.");
      input.setCustomValidity(count < 0 ? "Status message is too long (maximum is 100 characters)" : "");
      return count >= 0;
    }
    input.addEventListener("input", validate);
    validate();
    return {input, values, validate};
  }
  async function profileStatusFields(parent) {
    const status = await statusJson("/api/v4/user/status");
    const reportError = (error) => {
      document.dispatchEvent(new CustomEvent("forge:status-error", {detail:error.message}));
    };
    const fields = element("div", parent);
    const { values } = await statusFields(fields, status, reportError, true);
    parent.closest("form").addEventListener("formdata", ({formData}) => {
      for (const [name, value] of Object.entries(values())) {
        formData.set(`user[status][${name}]`, value);
      }
    });
    parent.querySelector("[data-profile-status]").hidden = true;
    parent.querySelector("[data-profile-current-status]").hidden = true;
  }
  async function statusDialog() {
    if (document.getElementById("set-user-status-modal")) return;
    const status=await statusJson("/api/v4/user/status");
    if (document.getElementById("set-user-status-modal")) return;
    const opener=document.activeElement;
    const modal=element("dialog",document.body,"","dash-status-modal");
    modal.id="set-user-status-modal";modal.setAttribute("aria-labelledby","dash-status-title");
    const heading=element("div",modal,"","dash-status-heading");
    element("h2",heading,"Set a status").id="dash-status-title";
    const close=button(heading,"",()=>modal.close(),"dash-status-close");
    close.setAttribute("aria-label","Close");icon(close,"close");
    const form=element("form",modal,"","dash-status-form");
    const {input, values, validate} = await statusFields(form, status, showError);
    const error=element("p",form,"","dash-status-error");error.setAttribute("role","alert");error.hidden=true;
    function showError(problem) { error.textContent=problem.message;error.hidden=false; }
    const actions=element("div",form,"","dash-status-actions");
    const remove=button(actions,"Remove status",()=>saveForm(true),"dash-status-button");
    const submit=element("button",actions,"Set status","dash-status-button is-primary");submit.type="submit";
    input.addEventListener("input", updateSubmit);
    function updateSubmit() { submit.disabled=!validate(); }
    updateSubmit();
    async function saveForm(deleting) {
      submit.disabled=remove.disabled=true;error.hidden=true;
      const data=values();
      data.emoji ||= null;
      data.message ||= null;
      if (data.clear_status_after === "") data.clear_status_after=null;
      try {
        const saved=await statusJson("/api/v4/user/status",{
          method:deleting?"PUT":"PATCH",headers:{"Content-Type":"application/json"},body:JSON.stringify(deleting?{}:data),
        });
        document.dispatchEvent(new CustomEvent("forge:status-changed",{detail:saved || {}}));
        modal.close();
      } catch (problem) {
        showError(problem);remove.disabled=false;updateSubmit();
      }
    }
    form.onsubmit=e=>{e.preventDefault();saveForm(false);};
    modal.addEventListener("close",()=>{modal.remove();opener?.focus();},{once:true});
    modal.showModal();input.focus();
  }
  async function home() {
    const user=await json("/api/v4/user");
    const root=start("Home","home");
    const greet=testId(element("div",root,"","dash-greeting"),"homepage-greeting-header");
    const profile=testId(button(greet,"",()=>run(statusDialog),"dash-status-trigger"),"status-modal-trigger");
    const img=element("img",profile);img.src=user.avatar_url;img.alt="avatar for "+user.name;img.width=72;img.height=72;
    document.addEventListener("forge:status-changed",event=>run(()=>applyStatus(profile,event.detail)));
    run(async()=>applyStatus(profile,await json("/api/v4/user/status")));
    const title=element("div",greet);
    testId(element("h2",title,user.name),"greeting-name");
    const hour = new Date().getHours();
    testId(element("p",title,hour<5 || hour>=18?"Good evening":hour<12?"Good morning":"Good afternoon"),"greeting-message");
    const grid=element("div",root,"","dash-home-grid");
    const left=element("div",grid,"","dash-stack");const right=element("aside",grid,"","dash-stack");
    locally(right,user);
    await Promise.all([todos(left),feed(left,false),myReviews(right),quickAccess(right,user)]);
  }
  const groupUrl=path=>"/groups/"+path.split("/").map(encodeURIComponent).join("/");
  async function groupDetail() {
    const group=await json("/api/v4/groups/"+encodeURIComponent(params.get("group")));
    if (group.access_level && !group.archived && !group.pending_deletion) return groupPage(group);
    const root=start(group.full_name,"index");heading(root,group.name);
    if (group.description) element("p",root,group.description);
    if (group.archived) element("p",root,"This group is archived and is read-only.");
    if (group.pending_deletion) element("p",root,group.permanent_deletion_date?
      "This group is scheduled for deletion on "+group.permanent_deletion_date+".":"A parent group is scheduled for deletion.");
    if (group.access_level===50) anchor(root,"General settings",groupUrl(group.full_path)+"/-/edit","dash-button");
    element("h2",root,"Subgroups and projects");
    const [children,projects]=await Promise.all([json(`/api/v4/groups/${group.id}/subgroups`),json(`/api/v4/groups/${group.id}/projects`)]);
    const list=element("ul",root,"","dash-list");
    for (const item of [...children,...projects]) anchor(element("li",list,"","dash-group-row"),item.name,item.web_url);
  }
  async function groups() {
    if (location.hash==="#group-create") {location.replace("/groups/new#create-group-pane");return;}
    const explore=location.pathname.startsWith("/explore");
    const tab=location.pathname.split("/")[3] || (explore?"active":"member");
    if (explore && !location.pathname.endsWith("/"+tab)) navigationHistory.replaceState(null,"","/explore/groups/"+tab+location.search);
    const q=new URLSearchParams(location.search);q.set("tab",(explore?"explore-":"")+tab);
    const result=await json("/api/dashboard/groups?"+q);
    const title=explore?"Explore groups":"Groups";
    const root=start(title,"index");const actions=heading(root,title);
    if (!explore) testId(anchor(actions,"Explore groups","/explore/groups","dash-button"),"explore-groups-button");
    if (result.viewer) testId(anchor(actions,"New group","/groups/new","dash-button dash-primary"),"new-group-button");
    if (explore) {
      const sub=element("p",root,"Below you will find all the groups that are public or internal. Contribute by requesting to join a group. ");
      anchor(sub,"Learn more","/help/user/group/_index.md#explore-groups");sub.append(".");
    }
    const tabs=element("div",root,"","dash-tabs");
    for (const [key,label] of [[explore?"active":"member",explore?"Active":"Member"],["inactive","Inactive"]]) {
      tabLink(tabs,label,(explore?"/explore/groups/":"/dashboard/groups/")+key+location.search,key===tab,explore?undefined:result[key==="member"?"active":"inactive"]);
    }
    const panel=element("div",root,"","dash-project-panel");
    searchBar(panel,q.get("filter")||"",q.get("sort")||"created_desc",result.viewer||"anonymous",true);
    async function renderList(parent,items) {
      const list=testId(element("ul",parent,"","dash-list dash-group-tree"),"nested-groups-projects-list");
      for (const item of items) {
        const li=testId(element("li",list),"group-row");const row=element("div",li,"","dash-group-row");
        const toggle=button(row,"",()=>run(async()=>{
          const open=toggle.getAttribute("aria-expanded")!=="true";toggle.setAttribute("aria-expanded",String(open));
          const existing=li.querySelector(":scope > .dash-group-children");
          if (existing) {existing.hidden=!open;return;}
          if (!open) return;
          toggle.disabled=true;
          try {
            const children=new URLSearchParams(q);children.set("parent_id",item.id);children.delete("page");
            const value=await json("/api/dashboard/groups?"+children);const branch=element("div",li,"","dash-group-children");const nested=await renderList(branch,value.items);
            async function moreGroups(page) {
              children.set("page",page);const next=await json("/api/dashboard/groups?"+children);
              await renderList(branch,next.items);
              if (page*20<next.total) button(branch,"Show more subgroups",event=>{event.currentTarget.remove();run(()=>moreGroups(page+1));});
            }
            if (value.total>value.items.length) button(nested,"Show more subgroups",event=>{event.currentTarget.remove();run(()=>moreGroups(2));});
            async function moreProjects(page) {
              const response=await requestApi(`/api/v4/groups/${item.id}/projects?per_page=20&page=${page}`);
              if (!response.ok) throw new Error("Projects could not be loaded.");
              for (const project of await response.json()) {
                const row=element("li",nested,"","dash-group-row");icon(row,"project");anchor(row,project.name,project.web_url);
              }
              const next=Number(response.headers.get("X-Next-Page"));
              if (next>page) button(nested,"Show more projects",event=>{event.currentTarget.remove();run(()=>moreProjects(next));});
            }
            await moreProjects(1);
          }finally{toggle.disabled=false;}
        }),"dash-group-toggle");toggle.setAttribute("aria-label","Expand "+item.name);toggle.setAttribute("aria-expanded","false");
        toggle.hidden=!item.children && !item.project_count;icon(toggle,"chevron-right");
        const avatar=element("div",row,item.name[0]||"","dash-avatar");avatar.setAttribute("aria-hidden","true");
        const info=element("div",row,"","dash-group-name");const name=anchor(info,item.name,groupUrl(item.full_path));testId(name,"group-name");
        if (item.access_level) element("span",info,roleNames[item.access_level],"dash-role");
        if (item.inactive) element("span",info,item.pending_deletion?"Pending deletion":"Archived","dash-role");
        const meta=element("div",row,"","dash-stats");
        for (const [symbol,label,count] of [["project","Projects",item.project_count],["users","Members",item.direct_members]]) {
          const stat=element("span",meta);stat.title=label;icon(stat,symbol);stat.append(" "+count);
        }
        if (item.access_level===50) {
          const menu=element("details",row,"","dash-menu");const summary=element("summary",menu);summary.setAttribute("aria-label","Actions");icon(summary,"ellipsis_v");
          const options=element("div",menu,"","dash-menu-list");
          anchor(options,"General settings",groupUrl(item.full_path)+"/-/edit");
          if (!item.inactive) anchor(options,"New subgroup","/groups/new?parent_id="+item.id+"#create-group-pane");
          if (item.marked) button(options,"Restore group",()=>{
            menu.open=false;
            if (window.confirm("Restore group "+item.name+"?")) run(async()=>{
              await sendJson("/api/v4/groups/"+item.id+"/restore");await groups();
            });
          });
          if (!item.pending_deletion && (item.self_archived || !item.inactive)) button(options,item.inactive?"Unarchive group":"Archive group",()=>{
            menu.open=false;
            if (window.confirm(`${item.inactive?"Unarchive":"Archive"} group ${item.name}?`)) run(async()=>{
              await sendJson(`/api/v4/groups/${item.id}/${item.inactive?"unarchive":"archive"}`,undefined);await groups();
            });
          });
        }
      }
      return list;
    }
    if (result.items.length) await renderList(panel,result.items);
    else {
      const empty=testId(element("div",panel,"","dash-empty"),"groups-empty-state");
      const img=element("img",empty);img.src="/assets/dashboard/empty-groups-md.svg";img.alt="";img.width=144;img.height=144;
      const search=Boolean(q.get("filter"));
      element("h2",empty,search?"No results found":tab==="inactive"?"You don't have any inactive groups.":explore?"No groups found":"You don't have any groups yet.");
      element("p",empty,search?"Edit your search and try again.":tab==="inactive"?"Groups that are archived or pending deletion will appear here.":"A group is a collection of several projects. If you organize your projects under a group, it works like a folder.");
    }
    pager(panel,Number(q.get("page")||1),result.total);
  }
  const groupModes=[
    ["create-group-pane","Create group","Assemble related projects together and grant members access to several projects at once.","group-new"],
    ["import-group-pane","Import group","Import a group and related data from another GitLab instance.","group-import"]
  ];
  async function newGroup() {
    const root=start("New Group","creation");const parentId=params.get("parent_id");
    const parent=parentId?await json("/api/v4/groups/"+encodeURIComponent(parentId)):null;
    const mode=groupModes.find(([key])=>location.hash==="#"+key);
    if (!mode) {
      heading(root,"Create new group");
      for (const [id,title,description,asset] of groupModes) {
        const card=testId(anchor(root,"","#"+id,"dash-create-option"),"panel-link");
        const img=element("img",card);img.src="/assets/dashboard/"+asset+".svg";img.alt="";
        const text=element("div",card);element("h3",text,parent && id==="create-group-pane"?"Create subgroup":title);element("p",text,description);
      }
    } else if (mode[0]==="import-group-pane") {
      heading(root,"Import group");element("p",root,"Migrate your existing groups from another instance of GitLab.");
      element("p",root,"Importing groups by direct transfer is currently disabled. Please ask your Administrator to enable it in the Admin settings. Remember to enable it also on the instance you are migrating from.");
      element("h2",root,"Import group from file");element("p",root,"Group archive import is unavailable on this instance.");
    } else {
      heading(root,parent?"Create subgroup":"Create group");
      const intro=element("p",root);anchor(intro,"Groups","/help/user/group/_index");intro.append(" allow you to manage and collaborate across multiple projects. Members of a group have access to all of its projects.");
      const sub=element("p",root,"Groups can also be nested by creating ");anchor(sub,"subgroups","/help/user/group/subgroups/_index");sub.append(".");
      const form=element("form",root,"","dash-create-form");
      const name=inputField(form,"Group name","group-name-field");name.placeholder="My group";name.maxLength=255;
      element("small",name.parentNode,"Start with a letter, digit, emoji, or underscore.");
      element("small",name.parentNode,"Your group name must not contain a period if you intend to use SCIM integration, as it can lead to errors.");
      const slug=inputField(form,"Group URL","group-path-field");slug.placeholder="my-awesome-group";slug.maxLength=64;
      const prefix=element("span",slug.parentNode,location.origin+"/"+(parent?parent.full_path+"/":""),"dash-group-prefix");slug.before(prefix);
      let manual=false;slug.oninput=()=>{manual=slug.value.length>0;};name.oninput=()=>{if(!manual)slug.value=name.value.trim().toLowerCase().replace(/[^a-z0-9_.-]+/g,"-").replace(/^-+|-+$/g,"");};
      const vis=element("fieldset",form);element("legend",vis,"Visibility level");
      const note=element("p",vis,"Who will be able to see this group? ");anchor(note,"View the documentation","/help/user/public_access.md");
      for (const [i,value,text,desc] of [[0,"private","Private","The group and its projects can only be viewed by members."],[1,"internal","Internal","The group and any internal projects can be viewed by any logged in user except external users."],[2,"public","Public","The group and any public projects can be viewed without any authentication."]]) {
        const label=element("label",vis,"","dash-radio");const radio=element("input",label);radio.type="radio";radio.name="visibility";radio.value=value;
        radio.checked=value==="private";radio.disabled=parent && i>["private","internal","public"].indexOf(parent.visibility);label.append(" "+text);element("small",label,desc);
      }
      if (!parent) {
        const section=element("fieldset",form);element("legend",section,"Now, personalize your GitLab experience");
        element("p",section,"We'll use this to help surface the right features and information to you.");
        element("strong",section,"Who will be using this group?");
        for (const [value,title] of [["true","My company or team"],["false","Just me"]]) {
          const label=element("label",section,"","dash-radio");const radio=element("input",label);radio.type="radio";radio.name="company";radio.value=value;label.append(" "+title);
        }
        const label=element("label",section,"What will you use this group for?","dash-control");const job=element("select",label);job.name="purpose";
        for (const [key,title] of [["",""],["basics","I want to learn the basics of Git"],["move_repository","I want to move my repository to GitLab from somewhere else"],["code_storage","I want to store my code"],["exploring","I want to explore GitLab to see if it’s worth switching to"],["ci","I want to use GitLab CI with my existing repository"],["other","A different reason"]]) {element("option",job,title).value=key;}
      }
      const footer=element("div",form,"","dash-actions");const submit=testId(element("button",footer,parent?"Create subgroup":"Create group","dash-button dash-primary"),"create-group-button");submit.type="submit";
      anchor(footer,"Cancel",parent?groupUrl(parent.full_path):"/dashboard/groups","dash-button");
      form.onsubmit=event=>{event.preventDefault();if(submit.disabled)return;submit.disabled=true;run(async()=>{try {
        const data={name:name.value,path:slug.value,visibility:form.elements.visibility.value};
        if (parent)data.parent_id=parent.id;
        else {if(form.elements.company.value)data.setup_for_company=form.elements.company.value==="true";if(form.elements.purpose.value)data.jobs_to_be_done=form.elements.purpose.value;}
        const resp=await (await sendJson("/api/v4/groups",data)).json();location.href=groupUrl(resp.full_path);
      }finally {submit.disabled=false;}});};
    }
    window.onhashchange=()=>run(newGroup);
  }
  const creationModes = [
    ["blank_project","Create blank project","Create a blank project to store your files, plan your work, and collaborate on code, among other things.","project-create-new-sm"],
    ["create_from_template","Create from template","Create a project pre-populated with the necessary files to get you started quickly.","project-create-from-template-sm"],
    ["import_project","Import project","Migrate your data from an external source like GitHub, Bitbucket, or another instance of GitLab.","project-import-sm"]
  ];
  function inputField(parent, label, id) {
    const group=element("label",parent,label,"dash-control");
    const input=testId(element("input",group),id);
    input.required=true;
    return input;
  }
  async function blankProject(root) {
    const user=await json("/api/v4/user");
    const form=element("form",root,"","dash-create-form");
    const name=inputField(form,"Project name","project-name");
    name.placeholder="My project";name.maxLength=255;
    element("small",name.parentNode,"Start with a letter, digit, emoji, or underscore.");
    const paths=element("div",form,"","dash-create-path");
    const namespaceField=element("label",paths,"Project URL","dash-control");
    const selects=element("span",namespaceField,"","dash-path-picker");
    element("span",selects,location.origin+"/");
    const namespace=testId(element("select",selects),"select-namespace-dropdown");
    const personal=element("option",namespace,user.username); personal.value="";
    let pageNum=1;
    while (pageNum) {
      const response=await requestApi("/api/v4/groups?per_page=100&page="+pageNum);
      if (!response.ok) throw new Error("Group namespaces could not be loaded");
      for (const group of await response.json()) {
        const threshold={owner:50,maintainer:40,developer:30,noone:51}[group.project_creation_level];
        if (group.access_level>=threshold) {
          const option=element("option",namespace,group.full_path);option.value=group.id;
          option.selected=String(group.id)===params.get("namespace_id");
        }
      }
      pageNum=Number(response.headers.get("X-Next-Page")||0);
    }
    const slug=inputField(paths,"Project slug","project-path");
    slug.pattern="[a-z][a-z0-9_\\-]{0,63}";slug.maxLength=64;
    let customized=false;
    slug.oninput=()=>{customized=slug.value!=="";};
    function updateSlug() {
      if (!customized) slug.value = name.value.toLowerCase().trim().replace(/[^a-z0-9_]+/g,"-").replace(/^-+|-+$/g,"");
    }
    name.oninput = updateSlug;
    updateSlug();
    const visibility=element("fieldset",form);element("legend",visibility,"Visibility Level");
    for (const [value,text,desc] of [
      ["private","Private","Project access must be granted explicitly to each user. If this project is part of a group, access is granted to members of the group."],
      ["internal","Internal","The project can be accessed by any logged in user except external users."],
      ["public","Public","The project can be accessed without any authentication."]
    ]) {
      const label=element("label",visibility,"","dash-radio");
      const radio=element("input",label);radio.type="radio";radio.name="visibility";radio.value=value;
      radio.checked=value==="private";label.append(" "+text);
      element("small",label,desc);
    }
    const config=element("fieldset",form);element("legend",config,"Project Configuration");
    const choice=element("label",config,"","dash-radio");
    const readme=testId(element("input",choice),"initialize-with-readme-checkbox");
    readme.type="checkbox";readme.checked=true;choice.append(" Initialize repository with a README");
    element("small",choice,"Allows you to immediately clone this project’s repository. Skip this if you plan to push up an existing repository.");
    const footer=element("div",form,"","dash-actions");
    const create=testId(element("button",footer,"Create project","dash-button dash-primary"),"project-create-button");create.type="submit";
    anchor(footer,"Cancel","/dashboard/projects","dash-button");
    form.onsubmit=event=>{
      event.preventDefault();
      if (create.disabled) return;
      create.disabled=true;
      run(async()=>{
        try {
          const input={name:name.value,path:slug.value,initialize_with_readme:readme.checked,visibility:form.elements.visibility.value};
          if (namespace.value) input.namespace_id=Number(namespace.value);
          const result=await (await sendJson("/api/v4/projects",input)).json();
          location.href=result.web_url;
        } finally {create.disabled=false;}
      });
    };
  }
  async function newProject() {
    const root=start("New project","creation");
    const mode=creationModes.find(([id])=>location.hash==="#"+id);
    if (mode) {
      heading(root,mode[1]);element("p",root,mode[2],"dash-create-description");
      if (mode[0]==="blank_project") await blankProject(root);
      if (mode[0]==="import_project") {
        element("h2",root,"No import options available");
        element("p",root,"Contact an administrator to enable options for importing your project.");
      }
      if (mode[0]==="create_from_template") {
        element("p",root,"No project templates available.");
        anchor(root,"Create blank project","#blank_project","dash-button");
      }
    } else {
      heading(root,"Create new project");
      for (const [id,title,desc,asset] of creationModes) {
        const card=testId(anchor(root,"","#"+id,"dash-create-option"),"panel-link");
        const img=element("img",card);img.src="/assets/dashboard/"+asset+".svg";img.alt="";
        const text=element("div",card);element("h3",text,title);element("p",text,desc);
      }
    }
    window.onhashchange=()=>run(newProject);
  }
  const profileStatus = document.querySelector("[data-profile-status-fields]");
  if (profileStatus) profileStatusFields(profileStatus).catch(error => {
    document.dispatchEvent(new CustomEvent("forge:status-error", {detail:error.message}));
  });
  document.addEventListener("forge:set-status",()=>statusDialog().catch(error=>{
    document.dispatchEvent(new CustomEvent("forge:status-error",{detail:error.message}));
  }));
  return {home,projects,groups,groupDetail,newGroup,activity,newProject,recordView,statusEmoji};
})();
