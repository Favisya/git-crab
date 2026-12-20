"use strict";

function dashboardRoute() {
  const path = location.pathname;
  if (path === "/dashboard/merge_requests") {
    return personal;
  }
  if (path.startsWith("/groups/")) {
    const route = path.match(/^\/groups\/(.+?)\/-\/(issues|work_items|merge_requests)$/);
    if (route) {
      const group = route[1].split("/").map(decodeURIComponent).join("/");
      if (route[2]==="issues" || route[2]==="work_items") return () => groupWorkItems(group);
      return () => groupReviews(group);
    }
    params.set("group", path.slice("/groups/".length).split("/").map(decodeURIComponent).join("/"));
    return dashboard.groupDetail;
  }
  return null;
}

const dashboard = (() => {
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
    use.setAttribute("href", "/assets/icons-c33971e20f30a791de3ca935bad7098d65eac64b537ff98fed28c2589f917fd9.svg#" + name);
    svg.append(use);
    parent.append(svg);
  }
  function testId(el, id) { el.dataset.testid = id; return el; }
  function start(title, kind) {
    const root = byId("dashboard");
    root.hidden = false;
    root.replaceChildren();
    root.className = "dash-" + kind;
    document.title = title + " · GitCrab";
    return root;
  }
  function heading(root, title) {
    const row = element("div", root, "", "dash-heading");
    testId(element("h1", row, title), "page-heading");
    return testId(element("div", row, "", "dash-actions"), "page-heading-actions");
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
  const profileStatus = document.querySelector("[data-profile-status-fields]");
  if (profileStatus) profileStatusFields(profileStatus).catch(error => {
    document.dispatchEvent(new CustomEvent("forge:status-error", {detail:error.message}));
  });
  document.addEventListener("forge:set-status",()=>statusDialog().catch(error=>{
    document.dispatchEvent(new CustomEvent("forge:status-error",{detail:error.message}));
  }));
  return {groupDetail,recordView,statusEmoji};
})();
