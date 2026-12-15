// These services are gated by disabled features in the single-instance CE setup.
export async function initRecaptchaScript() {
  throw new Error('reCAPTCHA is unavailable on this instance');
}

export function captureException(error) {
  console.error(error);
}

export default {
  async get() {
    throw new Error('Cell discovery is unavailable on a single instance');
  },
};
