"use strict";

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
