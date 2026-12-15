export default { token: document.querySelector('meta[name="csrf-token"]')?.content ?? '' };
