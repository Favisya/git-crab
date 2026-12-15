"use strict";
const helpSearch = document.querySelector("[data-help-search]");
helpSearch?.addEventListener("click", () => document.querySelector(".shell-search").click());
const shortcuts = document.getElementById("help-shortcuts");
document.querySelector("[data-help-shortcuts]")?.addEventListener("click", () => shortcuts.showModal());
