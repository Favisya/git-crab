"use strict";

const boardQuery = `
  query BoardPage($path:ID!,$board:BoardID!,$list:ListID,$filters:BoardIssueInput,$after:String) {
    project: OWNER(fullPath:$path) {
      board(id:$board) {
        id name hideBacklogList hideClosedList
        lists(id:$list,issueFilters:$filters) {
          nodes {
            id title listType
            issues(first:20,after:$after) {
              count pageInfo { endCursor hasNextPage }
              nodes {
                id iid title webPath confidential
                milestone { title }
                labels { nodes { title color textColor } }
              }
            }
          }
        }
      }
    }
  }`;

async function planningGraphQL(query, variables) {
  const response = await (await sendJson("/api/graphql",{query,variables})).json();
  if (response.errors?.length) throw new Error(response.errors[0].message);
  return response.data;
}

async function planningOptions(url, list, field, valueField = field) {
  const page = new URL(url,location.origin);
  for (let next = 1; next; ) {
    page.searchParams.set("per_page","100");
    page.searchParams.set("page",next);
    const response = await requestApi(page,{cache:"no-store"});
    if (!response.ok) throw new Error("HTTP "+response.status);
    for (const item of await response.json()) {
      if (!item.archived && !Array.from(list.options).some(option=>option.value===String(item[valueField]))) {
        list.append(new Option(item[field],item[valueField]));
      }
    }
    next = Number(response.headers.get("X-Next-Page"));
  }
}

async function issueBoards(group) {
  const root = byId("planning-boards");
  const prefix = group ? pathParts.slice(1,separator) : parts;
  const path = prefix.map(decodeURIComponent).join("/");
  const owner = group ? "group" : "project";
  const api = "/api/v4/"+owner+"s/"+encodeURIComponent(path);
  const route = (group ? "/groups/" : "/")+prefix.join("/")+"/-/boards";
  const signedIn = !repositoryLocation.has("guest");
  const metadata = await json(api);
  const level = group ? metadata.access_level : effectiveLevel(metadata);
  const canEdit = signedIn && level>=15 && !metadata.archived && !metadata.marked_for_deletion_on;
  const canMove = signedIn && level>=15 && !metadata.archived && !metadata.marked_for_deletion_on;
  const boardId = pathParts[separator+2];
  root.hidden = false; workText(root);
  document.title = wi("Issue boards","Доски задач")+" · "+metadata.name;
  const picker = byId("planning-board-picker"), create = byId("planning-board-create"), filters = byId("planning-board-filter");
  const grid = byId("planning-board-grid"), listsForm = byId("planning-board-list-form");
  const empty = byId("planning-board-empty");
  const boardList = signedIn ? await json(api+"/boards?per_page=100") : (
    (await planningGraphQL(`query($path:ID!){project:${owner}(fullPath:$path){boards(first:100){nodes{id name}}}}`,{path})).project?.boards.nodes || []
  );
  for (const item of boardList) picker.add(new Option(item.name,String(item.id).split("/").at(-1)));
  picker.hidden = !picker.options.length;
  create.hidden = !canEdit || (group && picker.options.length>0);
  create.onsubmit = event => {
    event.preventDefault();
    run(async () => {
      const button = create.querySelector("button");
      button.disabled = true;
      try {
        const input = {[group?"groupPath":"projectPath"]:path,name:create.elements.name.value};
        const {createBoard} = await planningGraphQL(
          "mutation($input:CreateBoardInput!){createBoard(input:$input){board{id} errors}}",{input});
        if (createBoard.errors.length) throw new Error(createBoard.errors.join(" "));
        location.assign(route+"/"+createBoard.board.id.split("/").at(-1));
      } finally { button.disabled = false; }
    });
  };
  if (!picker.options.length) {
    empty.hidden = false;
    return;
  }
  if (boardId) {
    if (!Array.from(picker.options).some(option=>option.value===boardId)) {
      const result = await planningGraphQL(boardQuery.replace("OWNER",owner),{path,board:"gid://gitlab/Board/"+boardId});
      if (!result.project?.board) throw new Error("HTTP 404");
      picker.add(new Option(result.project.board.name,boardId));
    }
    picker.value = boardId;
  }
  picker.onchange = () => location.assign(route+"/"+picker.value+location.search);
  const board = "gid://gitlab/Board/"+picker.value;
  filters.hidden = false;
  for (const name of ["search","label","milestone"]) filters.elements[name].value = params.get(name) || "";
  const filterValues = () => ({
    search:filters.elements.search.value.trim() || null,
    labelName:filters.elements.label.value.split(",").map(value=>value.trim()).filter(Boolean),
    milestoneTitle:filters.elements.milestone.value.trim() || null
  });
  const query = boardQuery.replace("OWNER",owner);
  let current = 0, activeMove, dragging;
  function showList(label) {
    if (label.listType==="backlog") return wi("Open","Открытые");
    if (label.listType==="closed") return wi("Closed","Закрытые");
    return label.title;
  }
  async function move(card,source,target,neighbor) {
    if (!canMove || card.id===neighbor || activeMove) return;
    activeMove = true;
    try {
      const itemPath = new URL(card.webPath,location.origin).pathname.split("/-/")[0].slice(1);
      const input = {projectPath:itemPath,iid:card.iid,boardId:board,fromListId:source,toListId:target};
      if (neighbor) input.moveAfterId = neighbor;
      else input.positionInList = -1;
      const {issueMoveList} = await planningGraphQL(
        "mutation($input:IssueMoveListInput!){issueMoveList(input:$input){issue{id} errors}}",{input});
      if (issueMoveList.errors.length) throw new Error(issueMoveList.errors.join(" "));
      await load();
    } finally { activeMove = false; }
  }
  function addCards(column, connection, target, allLists, ready) {
    for (const card of connection.nodes) {
      const row = node("li","",column);
      row.dataset.testid = "board-card";
      row.dataset.boardCardId = card.id;
      row.className = "planning-card";
      link(row,card.title,card.webPath);
      if (card.confidential) node("small"," "+wi("Confidential","Конфиденциальная"),row);
      const meta = node("div","",row);
      meta.className = "planning-card-meta";
      node("small","#"+card.iid,meta);
      if (card.milestone) node("small",card.milestone.title,meta);
      for (const label of card.labels.nodes) {
        const badge = node("span",label.title,meta);
        badge.className = "planning-label";
        badge.style.backgroundColor = label.color;
        badge.style.color = label.textColor;
      }
      if (!canMove) continue;
      row.draggable = true;
      row.ondragstart = event => {
        dragging = {card,source:target};
        event.dataTransfer.effectAllowed = "move";
        event.dataTransfer.setData("text/plain",card.title);
      };
      row.ondragend = () => {dragging=undefined;};
      if (allLists.length<2) continue;
      const select = node("select","",row);
      select.setAttribute("aria-label",wi("Move work item","Переместить задачу"));
      select.add(new Option(wi("Move to…","Переместить…"),""));
      for (const list of allLists.filter(list=>list.id!==target)) select.add(new Option(showList(list),list.id));
      select.onchange = () => {
        const destination = select.value;
        if (ready() && destination) run(()=>move(card,target,destination));
        select.value = "";
      };
    }
  }
  async function load() {
    const generation = ++current, criteria = filterValues();
    const response = await planningGraphQL(query,{path,board,filters:criteria});
    if (generation!==current) return;
    if (!response.project?.board) throw new Error("HTTP 404");
    const rows = response.project.board.lists.nodes;
    grid.replaceChildren();
    empty.hidden = Boolean(rows.length);
    empty.textContent = wi("No lists to display.","Нет списков для показа.");
    for (const row of rows) {
      const column = node("section","",grid);
      column.className = "planning-column";
      column.dataset.testid = "board-list";
      const head = node("h3",showList(row),column);
      head.dataset.testid = "board-list-header";
      const count = node("span",String(row.issues.count),head);
      count.className = "planning-count";
      const cards = node("ul","",column);
      const more = node("button",wi("Show more","Показать ещё"),column);
      more.type = "button";
      let page = row.issues;
      addCards(cards,page,row.id,rows,()=>generation===current);
      more.hidden = !page.pageInfo.hasNextPage;
      more.onclick = () => run(async () => {
        more.disabled = true;
        try {
          const result = await planningGraphQL(query,{path,board,list:row.id,filters:criteria,after:page.pageInfo.endCursor});
          if (generation!==current) return;
          const list = result.project?.board?.lists.nodes[0];
          if (!list) return load();
          page = list.issues;
          addCards(cards,page,row.id,rows,()=>generation===current);
          count.textContent = String(page.count);
          more.hidden = !page.pageInfo.hasNextPage;
        } finally { more.disabled = false; }
      });
      if (canMove) {
        column.ondragover = event => {
          if (dragging) event.preventDefault();
        };
        column.ondrop = event => {
          event.preventDefault();
          const item = dragging;
          dragging = undefined;
          const neighbor = event.target.closest("[data-board-card-id]")?.dataset.boardCardId;
          if (item) run(()=>move(item.card,item.source,row.id,neighbor));
        };
      }
    }
  }
  filters.onsubmit = event => {
    event.preventDefault();
    const q = new URLSearchParams();
    for (const name of ["search","label","milestone"]) {
      const value = filters.elements[name].value.trim();
      if (value) q.set(name,value);
    }
    history.replaceState(null,"",route+"/"+picker.value+(q.size?"?"+q:""));
    run(load);
  };
  const labels = byId("planning-board-labels"), milestones = byId("planning-board-milestones");
  if (signedIn) {
    run(()=>planningOptions(api+"/labels",labels,"name"));
    const extra = group ? "&include_descendants=true" : "";
    run(()=>planningOptions(api+"/milestones?include_ancestors=true"+extra,milestones,"title"));
  }
  if (canEdit) {
    listsForm.hidden = false;
    const select = listsForm.elements.label;
    await planningOptions(api+"/labels",select,"name","id");
    listsForm.onsubmit = event => {
      event.preventDefault();
      if (select.value) run(async () => {
        await sendJson(api+"/boards/"+picker.value+"/lists",{label_id:Number(select.value)});
        select.value = "";
        await load();
      });
    };
  }
  await load();
}

function groupPlanningBase(group) {
  return {
    api:"/api/v4/groups/"+encodeURIComponent(group),
    path:"/groups/"+group.split("/").map(encodeURIComponent).join("/")+"/-/"
  };
}

function groupPlanningList(title) {
  const section = byId("planning-collection");
  section.hidden = false;
  byId("planning-collection-title").textContent = title;
  document.title = title;
  return {
    section, form:byId("planning-collection-form"),
    list:byId("planning-collection-list"), more:byId("planning-collection-more")
  };
}

async function groupPlanningMetadata(group, kind, iid) {
  const {api,path} = groupPlanningBase(group);
  const label = kind==="labels";
  const title = label ? wi("Labels","Метки") : wi("Milestones","Этапы");
  const {section,form,list,more} = groupPlanningList(title);
  workText(section);
  const search = form.elements.search;
  const state = form.elements.state;
  const groupInfo = await json(api);
  state.closest("label").hidden = label;
  byId("planning-collection-review-filters").hidden = true;
  if (iid) {
    const milestones = await json(api+"/milestones?iid="+encodeURIComponent(iid));
    const milestone = milestones[0];
    if (!milestone) throw new Error("HTTP 404");
    byId("planning-collection-title").textContent = milestone.title;
    form.hidden = true;
    const desc = byId("planning-collection-detail");
    await workProse(desc,milestone.description || "");
    desc.hidden = false;
    await issuePages(api+"/issues?"+new URLSearchParams({scope:"all",milestone:milestone.title}),list,more,(issue,row)=>{
      link(row,issue.title,issue.web_url);
    });
    return;
  }
  const add = byId("planning-collection-create");
  if (groupInfo.access_level>=30 && !groupInfo.archived) {
    const addTitle = add.elements.title;
    addTitle.closest("label").querySelector("span").textContent = label ? wi("Label name","Название метки") : wi("Milestone title","Название этапа");
    add.elements.color.closest("label").hidden = !label;
    add.hidden = false;
    add.onsubmit = event => {
      event.preventDefault();
      run(async()=>{
        const input = label ? {name:addTitle.value,color:add.elements.color.value} : {title:addTitle.value};
        await sendJson(api+"/"+kind,input);
        add.reset();
        await refresh();
      });
    };
  }
  async function refresh() {
    const q = new URLSearchParams();
    if (search.value.trim()) q.set("search",search.value.trim());
    if (!label && state.value) q.set("state",state.value);
    await issuePages(api+"/"+kind+"?"+q,list,more,(item,row)=>{
      if (label) {
        const name = link(row,item.name,path+"work_items?"+new URLSearchParams({labels:item.name}));
        name.classList.add("planning-label");
        name.style.backgroundColor = item.color;
        name.style.color = item.text_color;
      } else {
        link(row,item.title,item.web_url);
        node("small"," · "+item.state,row);
      }
      if (item.description) node("p",item.description,row);
    });
  }
  form.onsubmit = event => {event.preventDefault();run(refresh);};
  state.onchange = () => run(refresh);
  await refresh();
}

async function groupReviews(group) {
  const {api,path} = groupPlanningBase(group);
  const {section,form,list,more} = groupPlanningList(wi("Merge requests","Запросы на слияние"));
  workText(section);
  const fields = form.elements;
  fields.state.options[1].value = "opened";
  fields.state.options[1].text = wi("Open","Открытые");
  fields.state.add(new Option(wi("Merged","Слиты"),"merged"));
  for (const key of ["search","state","labels","milestone","order_by","sort"]) {
    if (params.get(key)) fields[key].value = params.get(key);
  }
  async function refresh() {
    const q = new URLSearchParams();
    for (const key of ["search","state","labels","milestone","order_by","sort"]) {
      if (fields[key].value.trim()) q.set(key,fields[key].value.trim());
    }
    history.replaceState(null,"",path+"merge_requests"+(q.size?"?"+q:""));
    await issuePages(api+"/merge_requests?"+q,list,more,(item,row)=>{
      link(row,item.title,item.web_url);
      node("small"," · !"+item.iid+" · "+item.state,row);
      if (item.milestone) node("small"," · "+item.milestone.title,row);
    });
  }
  form.onsubmit = event => {event.preventDefault(); run(refresh);};
  fields.state.onchange = () => run(refresh);
  await refresh();
}
