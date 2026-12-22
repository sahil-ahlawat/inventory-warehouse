export interface LeadRecord {
  account_id: string;
  lead_id: string;
  created_at: string;
  updated_at: string;
  version: number;
  is_deleted: number;
  source: string;
  status: string;
  assigned_to: string | null;
  email: string;
  phone: string;
  name: string;
  company: string;
  tags: string[];
  payload: string;
  external_id: string;
}

export interface LeadListResponse {
  items: LeadRecord[];
  next_cursor: string | null;
}

export interface LeadActionRecord {
  account_id: string;
  lead_id: string;
  seq: number;
  created_at: string;
  actor_user_id: string | null;
  actor_type: string;
  action: string;
  source: string;
  diff: string;
}

export interface LeadActionsResponse {
  account_id: string;
  lead_id: string;
  plan_code: string;
  action_log_limit: number;
  items: LeadActionRecord[];
}
