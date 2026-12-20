"use strict";
const helpSearch = document.querySelector("[data-help-search]");
helpSearch?.addEventListener("click", () => document.querySelector('[data-testid="super-topbar-search-button"]')?.click());
const shortcuts = document.getElementById("help-shortcuts");
document.querySelector("[data-help-shortcuts]")?.addEventListener("click", () => shortcuts.showModal());
