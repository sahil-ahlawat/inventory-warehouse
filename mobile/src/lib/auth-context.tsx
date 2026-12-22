import React, { createContext, useCallback, useContext, useEffect, useState } from "react";
import { apiRequest, type Role, type TokenPair } from "./api";
import { clearTokens, getTokens, saveTokens } from "./storage";

export interface MeResponse {
  user: {
    id: string;
    email: string;
    full_name: string;
    is_super_admin: boolean;
    email_verified: boolean;
  };
  active_account: {
    account_id: string;
    role: Role;
    plan_code: string;
    plan_name: string;
    action_log_limit: number;
    action_retention_days: number;
  };
  accounts: {
    account_id: string;
    account_name: string;
    role: Role;
  }[];
}

interface AuthContextValue {
  loading: boolean;
  me: MeResponse | null;
  setSession: (tokens: TokenPair) => Promise<void>;
  refreshMe: () => Promise<void>;
  logout: () => Promise<void>;
  isAdminOrAbove: boolean;
}

const AuthContext = createContext<AuthContextValue | null>(null);

export function AuthProvider({ children }: { children: React.ReactNode }) {
  const [loading, setLoading] = useState(true);
  const [me, setMe] = useState<MeResponse | null>(null);

  const refreshMe = useCallback(async () => {
    try {
      const data = await apiRequest<MeResponse>("/api/v1/auth/me");
      setMe(data);
    } catch {
      setMe(null);
    }
  }, []);

  useEffect(() => {
    (async () => {
      const { accessToken, refreshToken } = await getTokens();
      if (accessToken || refreshToken) {
        await refreshMe();
      }
      setLoading(false);
    })();
  }, [refreshMe]);

  const setSession = useCallback(
    async (tokens: TokenPair) => {
      await saveTokens(tokens.access_token, tokens.refresh_token);
      await refreshMe();
    },
    [refreshMe],
  );

  const logout = useCallback(async () => {
    try {
      const { refreshToken } = await getTokens();
      await apiRequest("/api/v1/auth/logout", {
        method: "POST",
        body: { refresh_token: refreshToken },
      });
    } catch {
      // Clear local session regardless of network errors
    }
    await clearTokens();
    setMe(null);
  }, []);

  const role = me?.active_account.role;
  const isAdminOrAbove = Boolean(
    me?.user.is_super_admin || role === "admin" || role === "owner",
  );

  return (
    <AuthContext.Provider value={{ loading, me, setSession, refreshMe, logout, isAdminOrAbove }}>
      {children}
    </AuthContext.Provider>
  );
}

export function useAuth(): AuthContextValue {
  const ctx = useContext(AuthContext);
  if (!ctx) throw new Error("useAuth must be used inside AuthProvider");
  return ctx;
}
