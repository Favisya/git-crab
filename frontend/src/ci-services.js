import toast from './toast.js';
import { uiLocale } from './locale.js';

export const FAILED_STATUS = 'failed';
export const fetchPolicies = {
  CACHE_AND_NETWORK: 'cache-and-network', NO_CACHE: 'no-cache', NETWORK_ONLY: 'network-only',
};
export const CI_FORM_POLLING_INTERVAL = 3000;
export const CI_FORM_MAX_POLLING_TIME = 15000;
export const capitalizeFirstCharacter = (value = '') => value.charAt(0).toUpperCase() + value.slice(1);
export const createAlert = ({ message }) => toast(message);
export const reportToSentry = (component, error) => console.error(component, error);
export const VARIANT_INFO = 'info';
export const VARIANT_WARNING = 'warning';

export function limitedCounterWithDelimiter(count) {
  return count > 1000 ? `${new Intl.NumberFormat(uiLocale).format(1000)}+` : count;
}

// The CE pipeline list never enables the Duo workflow.
export const buildFixPipelineContext = () => ({});
