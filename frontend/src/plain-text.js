// Rust supplies commit subjects as plain text.
const setText = (element, { value }) => { element.textContent = value; };
export default { bind: setText, update: setText };
