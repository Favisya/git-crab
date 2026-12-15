import { __ } from './locale.js';

export const STATUS_OPEN = 'opened';
export const STATUS_CLOSED = 'closed';
export const STATUS_MERGED = 'merged';
export const STATUS_LOCKED = 'locked';
export const STATE_CLOSED = 'CLOSED';
export const TYPE_ISSUE = 'issue';
export const NAMESPACE_PROJECT = 'project';
export const TYPE_MERGE_REQUEST = 'merge_request';
export const issuableTypeText = {
  [TYPE_ISSUE]: __('issue'),
  [TYPE_MERGE_REQUEST]: __('merge request'),
};
