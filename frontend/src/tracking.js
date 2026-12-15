// The original components call this hook for product telemetry. Forge does not enable it.
export const InternalEvents = {
  mixin: () => ({ methods: { trackEvent() {} } }),
};

export default {
  mixin: () => ({ methods: { track() {} } }),
  event() {},
};
