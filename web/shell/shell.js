/* Shared application chrome for the default GitLab 19.6 layout. */
(async () => {
  "use strict";

  const $ = selector => document.querySelector(selector);
  const svgNamespace = "http://www.w3.org/2000/svg";
  const isRussian = navigator.language.toLowerCase().startsWith("ru");
  const russian = {
    "Global navigation":"Глобальная навигация","Primary navigation":"Основная навигация","Breadcrumb":"Навигационная цепочка",
    "Homepage":"Главная","Skip to main content":"Перейти к основному содержимому","Search or go to…":"Найти или перейти к…",
    "Search":"Поиск","Create new…":"Создать…","Help":"Помощь","Collapse sidebar":"Свернуть боковую панель","Expand sidebar":"Развернуть боковую панель",
    "Open sidebar":"Открыть боковую панель","Close sidebar":"Закрыть боковую панель","Keyboard shortcuts":"Комбинации клавиш",
    "Close":"Закрыть","Sign out":"Выйти","User menu":"Меню пользователя","SSH keys":"SSH-ключи","Your work":"Ваша работа","Home":"Главная",
    "Projects":"Проекты","Groups":"Группы","Work items":"Рабочие элементы","Assigned work items":"Назначенные рабочие элементы",
    "Merge requests":"Запросы на слияние","To-Do List":"Список дел","To-do items":"Задачи","Activity":"Активность","Project":"Проект",
    "Issue boards":"Доски задач","Edit profile":"Редактировать профиль","User settings":"Настройки пользователя","User Settings":"Настройки пользователя","Password and authentication":"Пароль и аутентификация","Notifications":"Уведомления","Active sessions":"Активные сеансы","Access":"Доступ","Group":"Группа","Profile":"Профиль","Emails":"Электронная почта","Personal access tokens":"Персональные токены доступа","Explore":"Обзор","Pinned":"Закреплённое","Members":"Участники","Pipelines":"Конвейеры",
    "Browse all features":"Все возможности","Manage":"Управление","Plan":"План","Code":"Код","Build":"Сборка",
    "Deploy":"Развёртывание","Settings":"Настройки","General":"Общие","Repository":"Репозиторий","Compare revisions":"Сравнение ревизий","Integrations":"Интеграции","Webhooks":"Вебхуки",
    "Releases":"Релизы","New release":"Новый релиз","Repository settings":"Настройки репозитория","Fork project":"Создать форк проекта","Package registry":"Реестр пакетов","Labels":"Метки","Milestones":"Этапы","Wiki":"Вики","External wiki":"Внешняя вики","Forks":"Форки",
    "In this project":"В этом проекте","In GitCrab":"В GitCrab","New project/repository":"Новый проект/репозиторий",
    "New group":"Новая группа","New work item":"Новый рабочий элемент","New merge request":"Создать запрос на слияние",
    "GitLab documentation":"Документация GitLab","Places":"Места","Projects and groups":"Проекты и группы","No results found":"Ничего не найдено",
    "Branches":"Ветки","Commits":"Коммиты","Merge request":"Запрос на слияние","New pipeline":"Новый конвейер","Secure":"Безопасность","Operate":"Операции",
    "Monitor":"Отслеживание","Analyze":"Анализ","Tags":"Теги","Pinned items updated":"Закреплённые элементы обновлены","Could not update pinned items":"Не удалось обновить закреплённые элементы","Could not load pinned items":"Не удалось загрузить закреплённые элементы","Pin frequently used features for quick access.":"Закрепляйте часто используемые функции для быстрого доступа.","Snippets":"Сниппеты","New project":"Новый проект","Preferences":"Настройки","Sign in":"Войти",
  };
  const tr = value => isRussian && russian[value] || value;
  const text = (tag, value) => Object.assign(document.createElement(tag), {textContent: value});
  function icon(name) {
    const svg = document.createElementNS(svgNamespace, "svg");
    svg.setAttribute("aria-hidden","true");
    svg.setAttribute("class","shell-icon");
    const use = document.createElementNS(svgNamespace,"use");
    use.setAttribute("href","/assets/shell/icons.svg#" + name);
    svg.append(use);
    return svg;
  }
  document.querySelectorAll("[data-text]").forEach(el => {el.textContent=tr(el.dataset.text);});
  document.querySelectorAll("[aria-label]").forEach(el => {
    const value=el.getAttribute("aria-label");
    if (russian[value]) el.setAttribute("aria-label",tr(value));
  });
  document.querySelectorAll("[data-icon]").forEach(el=>el.prepend(icon(el.dataset.icon)));
  $(".shell-skip").textContent = tr("Skip to main content");

  const path = location.pathname.split("/").filter(Boolean);
  const query = new URLSearchParams(location.search);
  const separator = path.indexOf("-");
  const projectPath = path.length >= 2 && !["dashboard","explore","projects","users","groups","help","-"].includes(path[0])
    ? "/" + (separator < 0 ? path : path.slice(0,separator)).join("/") : "";
  // The pinned CE project menu uses the untranslated WorkItem|Work items key in ru.
  if (projectPath) delete russian["Work items"];
  const projectParts = projectPath ? projectPath.slice(1).split("/").map(decodeURIComponent) : [];
  const group = query.get("group") || (path[0]==="groups" && path[1] && path[1]!=="new"
    ? (separator<0?path.slice(1):path.slice(1,separator)).map(decodeURIComponent).join("/") : "");
  const groupRoot = "/groups/"+group.split("/").map(encodeURIComponent).join("/");
  const repositoryLocation = new URLSearchParams(document.querySelector('meta[name="repository-location"]')?.content);
  const guest = repositoryLocation.has("guest")
    || document.body.dataset.repositoryGuest === "true";
  const userSettings = path[0]==="-" && ["profile","user_settings"].includes(path[1]);
  const editProfile = "/-/user_settings/profile";
  const securitySettings = "/-/profile/two_factor_auth";
  const notificationSettings = "/-/profile/notifications";
  const home = ["Home","/dashboard/home","home"];
  const projects = ["Projects","/dashboard/projects","project"];
  const groups = ["Groups","/dashboard/groups","group"];
  const personal = [
    ["Work items","/dashboard/work_items","work-items"],
    ["Merge requests","/dashboard/merge_requests","merge-request"],
    ["To-Do List","/dashboard/todos","todo-done"],
  ];
  const dashboard = [home,projects,groups,...personal,["Milestones",null,"milestone"],["Snippets","/dashboard/snippets","snippet"],["Activity","/dashboard/activity","history"]];
  const root = key => projectPath + key;
  // Share the viewer's project permissions and display names with the page.
  const projectId = encodeURIComponent(projectParts.join("/"));
  const homeStats = separator < 0 && !query.size && !repositoryLocation.has("project-metadata");
  const wikiItems = [];
  const pagesItems = [];
  let issuesEnabled = false;
  let project;
  if (projectPath) {
    window.projectMetadata = fetch("/api/v4/projects/"+projectId+(homeStats?"?statistics=true":""),{cache:"no-store"})
      .then(reply=>reply.ok ? reply.json() : null).catch(()=>null);
    window.projectWikiLinks = fetch("/api/project-navigation/wiki/"+projectId,{cache:"no-store"})
      .then(reply=>reply.ok ? reply.json() : null).catch(()=>null);
    project = await window.projectMetadata;
    const wiki = await window.projectWikiLinks;
    if (wiki?.pages) pagesItems.push(["Pages",root("/-/pages")]);
    issuesEnabled = Boolean(wiki) && wiki.issues !== false;
    if (wiki?.tracker) wikiItems.push([wiki.tracker.title,wiki.tracker.link,null,"external_issue_tracker"]);
    if (wiki?.confluence) wikiItems.push(["Confluence",root("/-/wikis/-/confluence"),null,"confluence"]);
    else if (wiki?.builtin) wikiItems.push(["Wiki",root("/-/wikis")]);
    if (wiki?.external) wikiItems.push(["External wiki",wiki.external,null,"external_wiki"]);
  }
  const projectName = project?.name || projectParts.at(-1);
  const access = project?.permissions;
  const level = Math.max(access?.project_access?.access_level || 0, access?.group_access?.access_level || 0);
  const metadataOnly = repositoryLocation.has("project-metadata") || !project?.default_branch;
  const releases = project?.releases_access_level;
  const branch = project?.default_branch?.split("/").map(encodeURIComponent).join("/");
  const integrationSettings = projectPath && path[separator+1] === "settings" && path[separator+2] === "integrations";
  const hookSettings = level >= 40 || repositoryLocation.has("manage-webhooks") || path[separator+1] === "hooks" || integrationSettings
    ? [["Integrations",root("/-/settings/integrations")],["Webhooks",root("/-/hooks")]] : [];
  const issueItems = issuesEnabled ? [["Work items",root("/-/work_items")],["Issue boards",root("/-/boards")]] : [];
  const projectMenus = metadataOnly ? [
    ["Plan","planning",[...issueItems,...wikiItems]],
    ...(hookSettings.length ? [["Settings","settings",hookSettings]] : []),
  ] : [
    ["Manage","users",[["Members",root("?view=settings#members-view")],["Labels",root("?view=labels")]]],
    ["Plan","planning",[...issueItems,["Milestones",root("?view=milestones")],...wikiItems,["Snippets",root("/-/snippets")]]],
    ["Code","code",[...(project?.merge_requests_enabled === false ? [] : [["Merge requests",root("/-/merge_requests")]]),["Repository",root("/-/tree/"+branch+"?ref_type=heads")],["Commits",root("/-/commits/"+branch+"?ref_type=heads")],["Branches",root("/-/branches")],["Tags",root("/-/tags")],["Compare revisions",root("?view=compare")],["Forks",root("/-/forks")]]],
    ["Build","rocket",[["Pipelines",root("/-/pipelines")],["Pipeline schedules",root("/-/pipeline_schedules")]]],
    ["Secure","shield",[]],
    ["Deploy","deployments",[
      ...(releases === "disabled" || (releases === "private" && level < 10) ? [] : [["Releases",root("/-/releases")]]),
      ...(project?.packages_enabled === false || project?.package_registry_access_level === "disabled" ? [] : [["Package registry",root("/-/packages")]]),
      ...pagesItems,
    ]],
    ["Operate","cloud-pod",[]],
    ["Monitor","monitor",[]],
    ["Analyze","chart",[]],
    ...(level >= 40 ? [["Settings","settings",[["General",root("?view=settings")],["Repository",root("/-/settings/repository"),null,"repository"],...hookSettings]]] : []),
  ];
  const itemIds={
    "Members":"members","Labels":"labels","Issue boards":"issue_boards","Work items":"project_issue_list","Milestones":"milestones","Wiki":"project_wiki",
    "Merge requests":"project_merge_request_list","Repository":"files","Branches":"branches","Tags":"tags","Compare revisions":"compare",
    "Commits":"commits","Pipelines":"pipelines","Releases":"releases","Package registry":"packages_registry","General":"general",
  };
  const pinId=item=>item[3] || itemIds[item[0]];
  const itemsById=new Map(projectMenus.flatMap(([, ,items])=>items.filter(item=>pinId(item)).map(item=>[pinId(item),item])));
  let pinOrder=["project_overview","members","project_issue_list","branches","project_merge_request_list","pipelines"];
  let pinsLoaded=false;
  let savingPins=false;
  let hasBranches=false;
  const navCounts=new Map();
  let projectNav;
  function pinVisible(id) { return id!=="branches" || hasBranches; }
  function pinnedItems() {
    return pinOrder.filter(id=>pinVisible(id) && itemsById.has(id)).map(id=>itemsById.get(id));
  }
  function navItem(item) {
    const id=pinId(item);
    const link_classes=id==="external_issue_tracker" ? "shortcuts-external_tracker"
      : ["external_wiki","confluence"].includes(id) ? "shortcuts-"+id : undefined;
    return { id, title:tr(item[0]), link:item[1], link_classes, icon:item[2], is_active:isSelected(item) };
  }
  function togglePin(id) {
    if (!itemsById.has(id)) return;
    savePins(pinOrder.includes(id) ? pinOrder.filter(value=>value!==id) : [...pinOrder,id], id);
  }
  function movePin(source, target) {
    if (!pinOrder.includes(source) || !pinOrder.includes(target)) return;
    const next=pinOrder.filter(value=>value!==source);
    next.splice(next.indexOf(target),0,source);
    savePins(next,source);
  }
  function movePinBy(id, offset) {
    const visible=pinnedItems().map(pinId);
    const index=visible.indexOf(id);
    const target=visible[index+offset];
    if (index<0 || !target) return;
    const next=[...pinOrder];
    const sourceIndex=next.indexOf(id), targetIndex=next.indexOf(target);
    [next[sourceIndex],next[targetIndex]]=[next[targetIndex],next[sourceIndex]];
    savePins(next,id);
  }
  function pinStatus(message) { $("#shell-pin-status").textContent=message; }
  async function savePins(next, focusId) {
    if (!pinsLoaded || savingPins) return;
    savingPins=true;
    refreshPins();
    try {
      const r=await fetch("/-/users/pins",{method:"PUT",headers:{"Content-Type":"application/json"},body:JSON.stringify({panel:"project",menu_item_ids:next})});
      if (!r.ok) throw new Error("HTTP "+r.status);
      pinOrder=await r.json();
      pinStatus(tr("Pinned items updated"));
    } catch (e) { pinStatus(tr("Could not update pinned items")+" ("+e.message+")"); }
    finally {savingPins=false; await refreshPins();}
    if (focusId) {
      const control=Array.from($("#shell-menu").querySelectorAll(".shell-pin-action")).find(b=>b.dataset.itemId===focusId && b.offsetParent!==null);
      (control || $("#menu-section-button-pinned")).focus();
    }
  }
  function refreshPins() {
    if (projectNav) return projectNav.update({
      ids:pinOrder, items:pinnedItems().map(navItem), counts:Object.fromEntries(navCounts),
      pinEnabled:pinsLoaded && !savingPins,
    });
    const list=$("#shell-section-pinned [data-testid=pinned-nav-items]");
    if (list) list.replaceChildren(...pinnedItems().map(item=>menuLink(item,{selected:isSelected(item)})));
  }
  async function loadPinnedState() {
    if (!guest) {
      const r=await fetch("/api/account/navigation/pins?panel=project",{cache:"no-store"});
      if (!r.ok) throw new Error("HTTP "+r.status);
      pinOrder=await r.json();
      pinsLoaded=true;
      refreshPins();
    }
  }
  async function loadProjectCounters() {
    const api="/api/v4/projects/"+projectId;
    const requests=[["branches","/repository/branches?per_page=1"],["project_issue_list","/issues?state=opened&per_page=1"],["project_merge_request_list","/merge_requests?state=opened&per_page=1"]];
    await Promise.allSettled(requests.filter(([id])=>!guest || id==="branches").map(async ([id,path])=>{
      const r=await fetch(api+path);
      if (!r.ok)return;
      if (id==="branches") hasBranches=(await r.json()).length>0;
      else if (r.headers.has("x-total")) navCounts.set(id,r.headers.get("x-total"));
      refreshPins();
    }));
  }
  const legacyView = ["issue","review","wiki","release","package","pipeline","job","milestone"].find(key=>query.has(key));
  const applicationView = legacyView || query.get("view");
  const routeView = separator < 0 ? null : path[separator+1];
  const translation = { issue:"Work items", "issue-new":"Work items", review:"Merge requests", release:"Releases", package:"Package registry", pipeline:"Pipelines", job:"Pipelines", milestone:"Milestones",
    pages:"Pages", artifacts:"Artifacts", environments:"Environments", history:"Commits", file:"Repository", new:"Repository", edit:"Repository", blame:"Repository", snippets:"Snippets", boards:"Issue boards", issues:"Work items", work_items:"Work items", merge_requests:"Merge requests", pipelines:"Pipelines",
    jobs:"Pipelines", pipeline_schedules:"Pipeline schedules", wiki:"Wiki", "wiki-pages":"Wiki", wikis:"Wiki", packages:"Package registry", releases:"Releases", reviews:"Merge requests",
    compare:"Compare revisions", forks:"Forks", settings:"General", hooks:"Webhooks", labels:"Labels", milestones:"Milestones", blob:"Repository",
    tree:"Repository", commits:"Commits", branches:"Branches", tags:"Tags", commit:"Commits", todos:"To-Do List", keys:"SSH keys",
    projects:"Projects", groups:"Groups", activity:"Activity", home:"Home","assigned-issues":"Work items","assigned-merge-requests":"Merge requests" };
  const repositorySettings = routeView==="settings" && path[separator+2]==="repository";
  function isSelected(item) {
    if (item[0]==="Repository") return repositorySettings ? pinId(item)==="repository" : currentItem==="Repository" && pinId(item)==="files";
    return item[0]===currentItem;
  }
  const settingsTitles = new Map([["profile","Profile"],["emails","Emails"],["personal_access_tokens","Personal access tokens"],["ssh_keys","SSH keys"],["notifications","Notifications"],["active_sessions","Active sessions"]]);
  const currentItem = projectPath
    ? integrationSettings ? "Integrations"
    : location.pathname===root("/-/wikis/-/confluence") ? "Confluence"
    : repositorySettings ? "Repository settings"
    : applicationView==="settings" && location.hash==="#members-view" ? "Members"
    : translation[routeView || applicationView] || ""
    : userSettings ? (settingsTitles.get(path[2]) || "Password and authentication")
    : group && routeView==="edit" ? "General" : query.has("profile") ? "Profile"
    : translation[routeView || applicationView || path[1]] || (group ? "Group" : "Home");

  function menuLink(item, options={}) {
    const [label,url,symbol] = item;
    const a = document.createElement(url?"a":"span");
    if (url) a.href=url;
    else a.setAttribute("aria-disabled","true");
    a.className = "shell-row";
    if (item[3]==="external_wiki" || item[3]==="external_issue_tracker") {
      a.target="_blank";
      a.rel="noopener noreferrer";
    }
    const title = options.avatar ? label : tr(label);
    a.setAttribute("aria-label",title);
    a.dataset.testid="nav-item-link";
    a.dataset.qaSubmenuItem=label;
    if (options.selected) a.setAttribute("aria-current","page");
    if (symbol) a.append(icon(symbol));
    if (options.avatar) {
      const avatar=text("span",Array.from(label)[0]?.toLocaleUpperCase() || "");
      avatar.className="shell-project-avatar";
      a.append(avatar);
    }
    a.append(text("span",title));
    return a;
  }

  const sidebar = $("#super-sidebar");
  const menu = $("#shell-menu");
  const media = matchMedia("(min-width:1200px)");
  const collapse = $("#shell-collapse");
  const mobileToggle = $(".shell-mobile-toggle");
  const overlay = $(".shell-backdrop");
  let condensed = false;
  try { condensed = localStorage.getItem("forge.sidebar.iconOnly") === "true"; } catch {}
  function layout(openMobile=false) {
    const compact = media.matches && condensed;
    const expanded = media.matches || openMobile;
    document.body.classList.toggle("shell-compact",compact);
    document.body.classList.toggle("shell-mobile-open",!media.matches && openMobile);
    sidebar.classList.toggle("super-sidebar-is-icon-only",compact);
    sidebar.inert=!expanded;
    overlay.hidden=media.matches || !openMobile;
    mobileToggle.setAttribute("aria-expanded",String(expanded));
    mobileToggle.setAttribute("aria-label",tr(openMobile?"Close sidebar":"Open sidebar"));
    const label=tr(compact?"Expand sidebar":"Collapse sidebar");
    collapse.setAttribute("aria-label",label);
    collapse.title=label;
    collapse.replaceChildren(icon(compact?"collapse-right":"collapse-left"),text("span",label));
  }
  collapse.addEventListener("click",()=>{
    condensed=!condensed;
    try { localStorage.setItem("forge.sidebar.iconOnly",String(condensed)); } catch {}
    layout();
  });
  function closeMobile() {
    if (!document.body.classList.contains("shell-mobile-open")) return;
    layout();
    mobileToggle.focus();
  }
  mobileToggle.addEventListener("click",()=>{
    const open=sidebar.inert;
    layout(open);
    if (open) menu.querySelector("a,button")?.focus();
    else mobileToggle.focus();
  });
  overlay.addEventListener("click",closeMobile);
  media.addEventListener("change",()=>{closeFlyout();layout();});
  layout();

  function section(label,symbol,items,open) {
    const button=document.createElement("button");
    button.type="button"; button.className="shell-row shell-section";
    button.classList.toggle("is-current",items.some(isSelected));
    button.disabled=!items.length && label!=="Pinned";
    button.setAttribute("aria-label",tr(label));
    button.dataset.testid="menu-section-button"; button.dataset.qaSectionName=label;
    button.append(icon(symbol),text("span",tr(label)),icon("chevron-right"));
    const list=document.createElement("div");
    list.id="shell-section-"+label.toLowerCase();
    list.dataset.testid="menu-section"; list.dataset.qaSectionName=label;
    list.className="shell-submenu";
    button.setAttribute("aria-controls",list.id);
    if (label==="Pinned") {
      const pinned=document.createElement("div");pinned.dataset.testid="pinned-nav-items";list.append(pinned);
      try { open=localStorage.getItem("forge.sidebar.pinsExpanded")!=="false"; } catch {}
      projectNav?.mountList(pinned,[],{pinned:true});
    } else if (projectNav && items.length) {
      projectNav.mountList(list,items.map(navItem));
    } else {
      list.append(...items.map(item=>menuLink(item,{selected:isSelected(item)})));
    }
    button.id="menu-section-button-"+label.toLowerCase();
    const expanded = state => {button.setAttribute("aria-expanded",String(state)); list.hidden=!state;};
    expanded(open);
    button.onclick=()=>{
      if (media.matches && condensed) {showFlyout(button,list);return;}
      expanded(list.hidden);
      if (label==="Pinned") try {localStorage.setItem("forge.sidebar.pinsExpanded",String(!list.hidden));} catch {}
    };
    menu.append(button,list);
  }
  let flyoutButton;
  function closeFlyout(focus=false) {
    const flyout=document.querySelector(".shell-flyout");
    if (!flyout)return;
    flyout.remove();
    const button=flyoutButton; flyoutButton=null;
    if (focus)button.focus();
  }
  function showFlyout(button,list) {
    const wasOpen=button===flyoutButton;
    closeFlyout();
    if (wasOpen)return;
    const flyout=document.createElement("div");
    flyout.id=button.id+"-flyout"; flyout.className="shell-flyout shell-popover";
    flyout.append(text("strong",button.getAttribute("aria-label")));
    for(const source of list.querySelectorAll("a")) {
      const a=source.cloneNode(true); a.removeAttribute("data-testid");flyout.append(a);
    }
    if (!flyout.querySelector("a"))return;
    document.body.append(flyout);
    const rect=button.getBoundingClientRect();
    flyout.style.top=Math.max(48,Math.min(rect.top,innerHeight-flyout.offsetHeight-8))+"px";
    flyoutButton=button;flyout.querySelector("a").focus();
  }
  function openDialog(dialog) {
    document.querySelectorAll(".shell-popup[open]").forEach(el=>el.open=false);
    closeMobile();
    if (!dialog.open) dialog.showModal();
  }
  $("#shell-context").textContent=tr(userSettings?"User settings":projectPath?"Project":group?"Group":path[0]==="explore"?"Explore":"Your work");
  if (projectPath) {
    const styleUrl="/assets/gitlab-ui/style.css";
    if (!document.querySelector(`link[href="${styleUrl}"]`)) {
      const sheet=document.createElement("link");
      sheet.rel="stylesheet"; sheet.href=styleUrl; document.head.append(sheet);
    }
    try {
      const {createSidebar}=await import("/assets/gitlab-ui/sidebar.js");
      projectNav=createSidebar({
        supportsPins:!guest, togglePin, movePin, movePinBy,
        emptyLabel:tr("Pin frequently used features for quick access."),
      });
    } catch {
      pinStatus(tr("Could not load pinned items"));
    }
    menu.append(menuLink([projectName,projectPath],{avatar:true,selected:currentItem===""}));
    section("Pinned","thumbtack",[],true);
    refreshPins();
    await loadPinnedState().catch(e=>pinStatus(tr("Could not load pinned items")+" ("+e.message+")"));
    if (!metadataOnly) loadProjectCounters();
    const browse=document.createElement("button");
    browse.type="button"; browse.className="shell-row shell-browse";
    browse.dataset.testid="feature-library-trigger"; browse.setAttribute("aria-label",tr("Browse all features"));
    browse.append(icon("feature-addition"),text("span",tr("Browse all features")));
    browse.onclick=()=>openDialog($("#shell-features-dialog"));
    menu.append(browse,document.createElement("hr"));
    const currentPin = !$("#shell-section-pinned").hidden && pinnedItems().some(isSelected);
    for (const [label,symbol,items] of projectMenus) {
      section(label,symbol,items,items.some(isSelected) && !currentPin);
      if (!items.length) continue;
      const heading=text("h3",tr(label));
      $("#shell-features").append(heading,...items.map(item=>menuLink(item)));
    }
  } else if (userSettings) {
    menu.append(menuLink(["Profile",editProfile,"profile"],{selected:currentItem==="Profile"}));
    menu.append(menuLink(["Emails","/-/profile/emails"],{selected:currentItem==="Emails"}));
    section("Access","key",[
      ["Password and authentication",securitySettings],
      ["Personal access tokens","/-/user_settings/personal_access_tokens"],
      ["SSH keys","/-/user_settings/ssh_keys"],
      ["Active sessions","/-/user_settings/active_sessions"],
    ],["Password and authentication","Personal access tokens","SSH keys","Active sessions"].includes(currentItem));
    menu.append(menuLink(["Notifications",notificationSettings,"notifications"],{selected:currentItem==="Notifications"}));
  } else if (group) {
    menu.append(menuLink([group,groupRoot],{avatar:true,selected:separator<0}));
    section("Plan","planning",[
      ["Work items",groupRoot+"/-/work_items"],["Issue boards",groupRoot+"/-/boards"],
      ["Labels",groupRoot+"/-/labels"],["Milestones",groupRoot+"/-/milestones"],
    ],["Work items","Issue boards","Labels","Milestones"].includes(currentItem));
    menu.append(menuLink(["Merge requests",groupRoot+"/-/merge_requests","merge-request"],{selected:currentItem==="Merge requests"}));
    if (repositoryLocation.has("group-settings") || routeView==="edit") {
      section("Settings","settings",[["General",groupRoot+"/-/edit"]],routeView==="edit");
    }
    menu.append(menuLink(groups),menuLink(projects));
  } else {
    dashboard.forEach(item=>menu.append(menuLink(item,{selected:item[0]===currentItem})));
  }
  const breadcrumbs=$(".shell-breadcrumbs ol");
  function crumb(label,url,current=!url) {
    const li=document.createElement("li");
    const el=text(url?"a":"span",label);
    if (url) el.href=url;
    if (current) el.setAttribute("aria-current","page");
    li.append(el); breadcrumbs.append(li);
    return el;
  }
  if (projectPath) {
    const names = project?.name_with_namespace?.split(" / ");
    projectParts.slice(0,-1).forEach((name,i)=>{
      const namespace = projectParts.slice(0,i+1).join("/");
      crumb(names?.length===projectParts.length ? names[i] : name,
        project?.namespace?.kind==="group" ? "/groups/"+namespace : "/?namespace="+encodeURIComponent(namespace));
    });
    crumb(projectName,currentItem?projectPath:null);
    if (currentItem) {
      const component=routeView?path[separator+2]:null;
      const iid=query.get("issue") || query.get("review") || component;
      const roots={Releases:"/-/releases",Forks:"/-/forks","Issue boards":"/-/boards","Work items":"/-/work_items","Merge requests":"/-/merge_requests","Wiki":"/-/wikis","Branches":"/-/branches","Tags":"/-/tags","Pipelines":"/-/pipelines","Pipeline schedules":"/-/pipeline_schedules"};
      let leaf;
      if(repositorySettings && path[separator+3]==="branch_rules") { roots[currentItem]="/-/settings/repository";leaf="Branch rule details"; }
      if (currentItem==="Releases" && component) leaf=component==="new"?tr("New release"):path.slice(separator+2).map(decodeURIComponent).join("/");
      if (currentItem==="Forks" && component==="new") leaf=tr("Fork project");
      if (currentItem==="Work items" && iid) leaf=iid==="new"?tr("New work item"):"#"+iid;
      if (currentItem==="Merge requests" && iid) leaf=iid==="new"?tr("New merge request"):"!"+iid;
      if (currentItem==="Branches" && component==="new") leaf=isRussian?"Новая ветка":"New branch";
      if (routeView==="pipelines" && component==="new") leaf=tr("New pipeline");
      if (routeView==="pipeline_schedules" && component) leaf=component==="new"?"New schedule":"#"+component;
      if (currentItem==="Tags" && component) leaf=component==="new"?(isRussian?"Новый тег":"New tag"):path.slice(separator+2).map(decodeURIComponent).join("/");
      if (currentItem==="Wiki" && (component || query.get("wiki"))) {
        const slug=component ? path.slice(separator+2).map(decodeURIComponent).join("/") : query.get("wiki");
        leaf=slug==="pages" ? (isRussian?"Страницы":"Pages") : slug.charAt(0).toLocaleUpperCase()+slug.slice(1);
      }
      crumb(tr(currentItem),leaf&&roots[currentItem]?projectPath+roots[currentItem]:null);
      if (leaf) crumb(leaf);
    }
  } else if (userSettings) {
    crumb(tr("User Settings"),editProfile);
    const keyTitle = $("[data-ssh-key-title]")?.dataset.sshKeyTitle;
    if (keyTitle) {
      crumb(tr("SSH keys"),"/-/user_settings/ssh_keys");
      crumb(keyTitle,location.pathname,true);
    } else {
      crumb(tr(path[2]==="profile"?"Edit profile":currentItem));
    }
  } else if (group) {
    crumb(tr("Groups"),groups[1]);
    crumb(group,routeView==="edit"?groupRoot:null);
    if (routeView==="edit") crumb(tr("General"));
  } else {
    crumb(tr(path[0]==="explore"?"Explore":"Your work"),"/dashboard/home");
    crumb(tr(path[0]==="projects" && path[1]==="new"?"New project":currentItem));
  }

  const permissions=$("#group-mfa-permissions");
  if (permissions) {
    const toggle=$("#js-permissions-settings .settings-toggle");
    const reveal=expanded=>{
      permissions.hidden=!expanded;
      toggle.textContent=expanded?"Collapse":"Expand";
      toggle.setAttribute("aria-expanded",String(expanded));
    };
    reveal(location.hash==="#js-permissions-settings");
    toggle.onclick=()=>reveal(permissions.hidden);
  }

  // GitLab collapses leading ancestors when the page actions leave too little space.
  const ancestors=[...breadcrumbs.children];
  const toggleLi=document.createElement("li");
  const toggleCrumbs=document.createElement("button");
  toggleCrumbs.type="button";toggleCrumbs.className="shell-crumb-more";
  toggleCrumbs.setAttribute("aria-label",isRussian?"Показать навигационную цепочку":"Show more breadcrumbs");
  toggleCrumbs.setAttribute("aria-expanded","false");toggleCrumbs.setAttribute("aria-controls","shell-hidden-crumbs");
  toggleCrumbs.append(icon("ellipsis_h"));toggleLi.append(toggleCrumbs);
  const crumbMenu=document.createElement("div");
  crumbMenu.id="shell-hidden-crumbs";crumbMenu.className="shell-popover";crumbMenu.hidden=true;
  $(".shell-breadcrumb-bar").append(crumbMenu);
  function closeCrumbs(focus=false) {
    crumbMenu.hidden=true;toggleCrumbs.setAttribute("aria-expanded","false");
    if(focus && toggleCrumbs.isConnected) toggleCrumbs.focus();
  }
  function fitCrumbs() {
    const hadFocus=toggleCrumbs===document.activeElement;
    closeCrumbs();
    toggleLi.remove();crumbMenu.replaceChildren();
    ancestors.forEach(li=>li.hidden=false);
    if(ancestors.length<2 || breadcrumbs.scrollWidth<=breadcrumbs.clientWidth+1)return;
    breadcrumbs.prepend(toggleLi);
    for(const li of ancestors.slice(0,-1)) {
      const a=li.firstElementChild.cloneNode(true);
      crumbMenu.append(a);li.hidden=true;
      if(breadcrumbs.scrollWidth<=breadcrumbs.clientWidth+1)break;
    }
    if(hadFocus)toggleCrumbs.focus();
  }
  toggleCrumbs.addEventListener("click",()=>{
    if(!crumbMenu.hidden){closeCrumbs(true);return;}
    crumbMenu.hidden=false;toggleCrumbs.setAttribute("aria-expanded","true");crumbMenu.querySelector("a")?.focus();
  });
  document.addEventListener("keydown",e=>{ if(e.key==="Escape" && !crumbMenu.hidden)closeCrumbs(true); });
  document.addEventListener("click",e=>{ if(!crumbMenu.hidden && !toggleLi.contains(e.target) && !crumbMenu.contains(e.target))closeCrumbs(); });
  new ResizeObserver(fitCrumbs).observe($(".shell-breadcrumbs"));
  document.fonts.ready.then(fitCrumbs);

  const shortcuts = $(".shell-shortcuts");
  const counters = [];
  const shortcutTargets = [
    ["issues-shortcut-button","Assigned work items","/api/dashboard/assigned-issues"],
    ["merge-requests-shortcut-button","Merge requests","/api/dashboard/assigned-merge-requests"],
    ["todos-shortcut-button","To-do items","/api/v4/todos"],
  ];
  if (!guest) personal.forEach((item,i)=>{
    const [id,title,api]=shortcutTargets[i];
    const a=document.createElement("a"); a.className="shell-action"; a.href=i===0?"/dashboard/issues":item[1];
    a.dataset.testid=id; a.title=tr(title); a.setAttribute("aria-label",tr(title));
    const count=text("span","");
    a.append(icon(item[2]),count); shortcuts.append(a);
    counters.push(async()=>{
      const r=await fetch(api+"?per_page=1");
      if (r.ok && r.headers.has("x-total")) {
        count.textContent=r.headers.get("x-total");
        a.setAttribute("aria-label",count.textContent+" "+tr(title));
      }
    });
  });
  async function userInfo() {
    const r=await fetch("/api/v4/user");
    if (!r.ok) return;
    const user=await r.json();
    if (user.is_admin) {
      const area=text("a",isRussian?"Администрирование":"Admin");
      area.href="/admin";
      area.dataset.testid="admin-area-link";
      $("#logout form")?.before(area);
    }
    const name=user.name || user.username;
    $("#shell-user-name").textContent=name;
    $("#shell-user-handle").textContent="@"+user.username;
    const avatar=$("[data-testid=user-avatar-content]");
    avatar.textContent=Array.from(name)[0]?.toLocaleUpperCase() || "";
    if (user.avatar_url && new URL(user.avatar_url,location.href).origin===location.origin) {
      const img=new Image(); img.alt=""; img.onload=()=>avatar.replaceChildren(img); img.src=user.avatar_url;
    }
    $(".shell-avatar").setAttribute("aria-label",isRussian?"Меню пользователя "+name:name+"’s menu");
    shortcuts.querySelector("a")?.setAttribute("href","/dashboard/issues?"+new URLSearchParams({assignee_username:user.username}));
    const workLink=menu.querySelector('a[href="/dashboard/work_items"]');
    if(workLink) workLink.search=new URLSearchParams({assignee_username:user.username});
    if (!$("#logout").hidden) return;
    // HTTP Basic has no browser session to revoke. Its account links remain available.
    $("#logout").hidden=false;
    $("#logout form").hidden=true;
  }
  if (guest) {
    $("#shell-create").hidden=true; $(".shell-divider").hidden=true;
    const signin=text("a",tr("Sign in")); signin.href="/users/sign_in"; signin.className="shell-action"; shortcuts.after(signin);
  } else {
    Promise.allSettled([...counters.map(load=>load()),userInfo()]);
  }

  function addCreate(title,key,href) {
    const a=text("a",tr(title)); a.href=href; a.dataset.testid="create_menu_item"; a.dataset.qaCreateMenuItem=key;
    $("#shell-create-items").append(a);
  }
  if (projectPath && !repositoryLocation.has("work-item-readonly")) {
    $("#shell-create-items").append(text("strong",tr("In this project")));
    const newWork=text("button",tr("New work item"));
    newWork.type="button"; newWork.dataset.testid="create_menu_item"; newWork.dataset.qaCreateMenuItem="new_work_item";
    newWork.onclick=()=>{
      $("#shell-create").open=false;
      if (document.dispatchEvent(new Event("shell:new-work-item",{cancelable:true}))) location.href=root("/-/work_items/new");
    };
    if (issuesEnabled) $("#shell-create-items").append(newWork);
    if (!metadataOnly && project?.merge_requests_enabled !== false) addCreate("New merge request","new_mr",root("/-/merge_requests/new"));
  }
  $("#shell-create-items").append(text("strong",tr("In GitCrab")));
  addCreate("New project/repository","general_new_project","/projects/new");
  addCreate("New group","general_new_group","/dashboard/groups#group-create");

  const searchDialog=$("#shell-search-dialog");
  const input=searchDialog.querySelector("input");
  const results=$("#shell-results");
  let catalogue=[];
  let requestId=0;
  const places=[["Your work","/dashboard/home","home"],["Explore","/explore/projects","project"]];
  if (!guest) places.push(["Profile","/?profile=me","users"]);
  async function search() {
    const value=input.value.trim();
    const request=++requestId;
    results.replaceChildren();
    const sections=[
      ["Places",places.filter(([title])=>tr(title).toLowerCase().includes(value.toLowerCase()))],
      ["Projects and groups",value?catalogue.filter(([title])=>title.toLowerCase().includes(value.toLowerCase())).slice(0,12):[
        ["Projects","/dashboard/projects","project"],["Groups","/dashboard/groups","group"]
      ]],
    ];
    if (value && !guest) {
      try {
        const r=await fetch("/api/v4/projects?"+new URLSearchParams({search:value,per_page:"12",simple:"true"}));
        if (r.ok) {
          const matches=await r.json();
          const unique=new Map(sections[1][1].map(item=>[item[1],item]));
          for(const p of matches) {
            const href="/"+p.path_with_namespace.split("/").map(encodeURIComponent).join("/");
            unique.set(href,[p.path_with_namespace,href,"project"]);
          }
          sections[1][1]=Array.from(unique.values()).slice(0,12);
        }
      } catch {}
    }
    if (request!==requestId) return;
    for (const [title,items] of sections) {
      if (!items.length) continue;
      results.append(text("h3",tr(title)));
      for (const item of items) {
        const a=menuLink(item);
        a.dataset.testid="places-item-link"; a.dataset.qaPlacesItem=item[0]; results.append(a);
      }
    }
    if (!results.children.length) results.append(text("p",tr("No results found")));
  }
  function showSearch() {
    openDialog(searchDialog);
    input.value=""; input.placeholder=tr("Search or go to…"); input.focus();
    catalogue=projectPath ? projectMenus.flatMap(([, ,items])=>items) : dashboard.filter(([,url])=>url);
    search();
  }
  document.querySelectorAll(".shell-search,.shell-small-search").forEach(b=>b.onclick=showSearch);
  input.oninput=search;
  searchDialog.addEventListener("keydown",e=>{
    const links=Array.from(results.querySelectorAll("a"));
    if (e.key==="Enter" && document.activeElement===input && links[0]) { e.preventDefault(); links[0].click(); }
    if (["ArrowDown","ArrowUp"].includes(e.key) && links.length) {
      e.preventDefault();
      const idx=links.indexOf(document.activeElement)+(e.key==="ArrowDown"?1:-1);
      links[(idx+links.length)%links.length].focus();
    }
  });
  document.querySelectorAll(".shell-dialog").forEach(d=>{
    d.querySelector("[data-close]").onclick=()=>d.close();
    d.addEventListener("click",e=>{if(e.target===d && (e.clientX<d.offsetLeft || e.clientX>d.offsetLeft+d.offsetWidth || e.clientY<d.offsetTop || e.clientY>d.offsetTop+d.offsetHeight))d.close();});
  });
  document.addEventListener("keydown",e=>{
    if (e.key==="Escape") {closeFlyout(true);closeMobile();document.querySelectorAll(".shell-popup[open]").forEach(el=>{el.open=false;el.querySelector("summary").focus();});}
    if (e.key==="/" && !e.ctrlKey && !e.metaKey && !e.altKey && !e.target.closest('input,textarea,select,[contenteditable=true],dialog')) {
      e.preventDefault(); showSearch();
    }
  });
  document.addEventListener("click",e=>{
    if (flyoutButton && !e.target.closest(".shell-flyout") && !flyoutButton.contains(e.target)) closeFlyout();
    document.querySelectorAll(".shell-popup[open]").forEach(el=>{if(!el.contains(e.target)) el.open=false;});
  });
})();
