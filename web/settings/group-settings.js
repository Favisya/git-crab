"use strict";

(async () => {
  const form = document.getElementById("group-details");
  const controls = document.getElementById("group-actions");
  const alert = document.getElementById("group-settings-message");
  const toggle = document.querySelector("#js-advanced-settings .settings-toggle");
  const path = "/api/v4/groups/" + form.dataset.id;

  function expand(show) {
    controls.hidden = !show;
    toggle.textContent = show ? "Collapse" : "Expand";
    toggle.setAttribute("aria-expanded", String(show));
  }
  toggle.onclick = () => expand(controls.hidden);
  expand(location.hash === "#js-advanced-settings");

  async function request(extra = "", method = "GET", data) {
    const reply = await fetch(path + extra, {
      method, cache: "no-store", headers: {"Content-Type": "application/json"},
      body: JSON.stringify(data)
    });
    const text = await reply.text();
    let result;
    try { result = JSON.parse(text); } catch { result = {message: text}; }
    if (!reply.ok) {
      const message = result.message || reply.statusText;
      throw new Error(typeof message === "string" ? message : JSON.stringify(message));
    }
    return result;
  }

  function message(text) {
    alert.textContent = text;
    alert.scrollIntoView({block: "nearest"});
  }
  async function perform(button, action) {
    button.disabled = true;
    try { await action(); }
    catch (error) { message(error.message); }
    finally { button.disabled = false; }
  }

  function add(tag, text, className = "") {
    const element = document.createElement(tag);
    element.textContent = text;
    element.className = className;
    controls.append(element);
    return element;
  }
  function button(label, action, danger = false) {
    const control = add("button", label, "gl-button btn btn-md gl-my-5 " + (danger ? "btn-danger" : "btn-default"));
    control.type = "button";
    control.onclick = () => perform(control, action);
    return control;
  }

  function confirmPath(path, title, warning, action, testId) {
    const dialog = document.getElementById("group-confirm");
    const field = dialog.querySelector("input");
    const submit = dialog.querySelector('[type="submit"]');
    document.getElementById("group-operation").textContent = title;
    document.getElementById("group-warning").textContent = warning;
    document.getElementById("group-phrase").textContent = path;
    field.value = "";
    submit.textContent = action;
    submit.dataset.testid = testId;
    submit.disabled = true;
    field.oninput = () => { submit.disabled = field.value !== path; };
    dialog.querySelector('[value="cancel"]').onclick = () => dialog.close("cancel");
    dialog.returnValue = "";
    return new Promise(resolve => {
      dialog.onclose = () => resolve(dialog.returnValue === "confirm" && field.value === path);
      dialog.showModal();
    });
  }
  async function init() {
    const group = await request();
    const save = form.querySelector("button");
    save.disabled = false;
    form.onsubmit = event => {
      event.preventDefault();
      perform(save, async () => {
        const input = Object.fromEntries(new FormData(form));
        if (input.path !== group.path && !confirm("Change this group’s URL and all project URLs?")) return;
        const updated = await request("", "PUT", input);
        if (updated.path !== group.path) location.assign(updated.web_url + "/-/edit");
        else message("Group settings saved.");
      });
    };
    if (group.pending_deletion && !group.marked_for_deletion_on) {
      add("p", "A parent group is scheduled for deletion. Restore the parent group first.");
      return;
    }
    if (group.marked_for_deletion_on) {
      add("h3", "Restore group", "gl-heading-3");
      add("p", "This group is scheduled for deletion on " + group.permanent_deletion_date + ".");
      button("Restore", async () => {
        const restored = await request("/restore", "POST");
        location.assign(restored.web_url);
      });
      if (!group.parent_id) return;
    } else {
      const operation = group.archived ? "Unarchive" : "Archive";
      add("h3", operation + " group", "gl-heading-3");
      add("p", "This affects all subgroups and projects in this group.");
      button(operation, async () => {
        await request("/" + operation.toLowerCase(), "POST");
        location.reload();
      }).dataset.testid = operation.toLowerCase() + "-button";
    }
    const permanent = !!group.marked_for_deletion_on;
    const label = permanent ? "Delete permanently" : "Delete";
    const warning = permanent ? "Permanently remove this group, its subgroups, and all their projects. This cannot be undone." :
      "Schedule this group and all its subgroups and projects for deletion.";
    add("h3", "Delete group", "gl-heading-3");
    add("p", warning);
    button(label, async () => {
      if (!await confirmPath(group.full_path, "Delete group", warning, "Yes, delete group", "confirm-delete-button")) return;
      const query = permanent ? "?" + new URLSearchParams({permanently_remove: "true", full_path: group.full_path}) : "";
      await request(query, "DELETE");
      location.assign(permanent ? "/dashboard/groups" : "/dashboard/groups/inactive");
    }, true);

    if (group.pending_deletion || group.archived) return;
    add("h3", "Transfer group", "gl-heading-3");
    add("p", "Inherited members and project URLs will change. The new parent may reduce project visibility.");
    const select = add("select", "", "form-control");
    select.setAttribute("aria-label", "Select destination namespace");
    select.dataset.testid = "transfer-group-namespace";
    select.add(new Option("Select namespace", ""));
    if (group.parent_id) select.add(new Option("No parent group", "root"));
    const move = button("Transfer group", async () => {
      if (!select.value) return;
      const target = select.value === "root" ? null : Number(select.value);
      if (!await confirmPath(group.full_path, "Transfer group",
        "Transfer " + group.full_path + " to " + select.selectedOptions[0].text + "?",
        "Transfer group", "confirm-danger-modal-button")) return;
      await request("/transfer", "POST", {group_id: target});
      message("Group transfer scheduled.");
      for (let attempt = 0; attempt < 20; attempt++) {
        await new Promise(resolve => setTimeout(resolve, 500));
        const latest = await request();
        if (latest.parent_id === target) {
          location.assign(latest.web_url);
          return;
        }
      }
      message("The transfer has not completed. Refresh the groups page to check its status.");
    });
    move.dataset.testid = "transfer-group-button";
    move.disabled = true;
    select.onchange = () => { move.disabled = !select.value; };
    for (let page = 1; ; page++) {
      const groups = await request("/transfer_locations?per_page=100&page=" + page);
      for (const item of groups) {
        if (!item.archived && !item.pending_deletion) select.add(new Option(item.full_path, String(item.id)));
      }
      if (groups.length < 100) break;
    }
  }

  try { await init(); } catch (error) { message(error.message); }
})();
