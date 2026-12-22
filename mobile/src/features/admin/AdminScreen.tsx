import * as Clipboard from "expo-clipboard";
import React, { useCallback, useEffect, useState } from "react";
import {
  ActivityIndicator,
  Alert,
  Pressable,
  ScrollView,
  StyleSheet,
  Text,
  TextInput,
  View,
} from "react-native";
import { apiRequest, type Role } from "@/lib/api";
import { useAuth } from "@/lib/auth-context";
import { theme } from "@/lib/config";

interface AccountDetail {
  id: string;
  name: string;
  plan_code: string;
  plan_name: string;
  plan_action_log_limit: number;
  action_log_limit_override: number | null;
  effective_action_log_limit: number;
}

interface Member {
  user_id: string;
  email: string;
  full_name: string;
  role: Role;
}

interface ApiKey {
  id: string;
  name: string;
  key_prefix: string;
  revoked_at: string | null;
}

const ASSIGNABLE_ROLES: Role[] = ["viewer", "agent", "manager", "admin"];

export function AdminScreen() {
  const { me, refreshMe } = useAuth();
  const [account, setAccount] = useState<AccountDetail | null>(null);
  const [members, setMembers] = useState<Member[]>([]);
  const [keys, setKeys] = useState<ApiKey[]>([]);
  const [loading, setLoading] = useState(true);

  const [inviteEmail, setInviteEmail] = useState("");
  const [inviteRole, setInviteRole] = useState<Role>("agent");
  const [newKeyName, setNewKeyName] = useState("");
  const [createdKey, setCreatedKey] = useState<string | null>(null);
  const [overrideN, setOverrideN] = useState("");

  const loadAll = useCallback(async () => {
    setLoading(true);
    try {
      const [acctRes, memRes, keyRes] = await Promise.all([
        apiRequest<AccountDetail>("/api/v1/accounts/current"),
        apiRequest<Member[]>("/api/v1/accounts/members"),
        apiRequest<ApiKey[]>("/api/v1/api-keys"),
      ]);
      setAccount(acctRes);
      setMembers(memRes);
      setKeys(keyRes);
      setOverrideN(
        acctRes.action_log_limit_override != null
          ? String(acctRes.action_log_limit_override)
          : "",
      );
    } catch (err) {
      Alert.alert("Admin load failed", err instanceof Error ? err.message : "Error");
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => {
    loadAll();
  }, [loadAll]);

  const onInvite = async () => {
    if (!inviteEmail.trim().includes("@")) return;
    try {
      await apiRequest("/api/v1/accounts/members", {
        method: "POST",
        body: { email: inviteEmail.trim(), role: inviteRole },
      });
      setInviteEmail("");
      loadAll();
    } catch (err) {
      Alert.alert("Invite failed", err instanceof Error ? err.message : "Error");
    }
  };

  const onUpdateRole = async (userId: string, role: Role) => {
    try {
      await apiRequest(`/api/v1/accounts/members/${userId}`, {
        method: "PATCH",
        body: { role },
      });
      loadAll();
    } catch (err) {
      Alert.alert("Update failed", err instanceof Error ? err.message : "Error");
    }
  };

  const onCreateKey = async () => {
    if (!newKeyName.trim()) return;
    try {
      const res = await apiRequest<{ key: string; api_key: ApiKey }>("/api/v1/api-keys", {
        method: "POST",
        body: { name: newKeyName.trim() },
      });
      setNewKeyName("");
      setCreatedKey(res.key);
      loadAll();
    } catch (err) {
      Alert.alert("Key creation failed", err instanceof Error ? err.message : "Error");
    }
  };

  const onRevokeKey = async (id: string) => {
    try {
      await apiRequest(`/api/v1/api-keys/${id}`, { method: "DELETE" });
      loadAll();
    } catch (err) {
      Alert.alert("Revoke failed", err instanceof Error ? err.message : "Error");
    }
  };

  const onSaveLimitOverride = async () => {
    if (!account) return;
    const trimmed = overrideN.trim();
    const parsed = trimmed === "" ? null : Number(trimmed);
    if (parsed !== null && (!Number.isInteger(parsed) || parsed < 1)) {
      Alert.alert("Invalid N", "Enter a positive integer or leave blank.");
      return;
    }
    try {
      await apiRequest(`/api/v1/admin/accounts/${account.id}`, {
        method: "PATCH",
        body: { action_log_limit_override: parsed },
      });
      await Promise.all([loadAll(), refreshMe()]);
      Alert.alert("Updated", "Action log limit updated immediately.");
    } catch (err) {
      Alert.alert("Update failed", err instanceof Error ? err.message : "Error");
    }
  };

  if (loading) {
    return (
      <View style={styles.center}>
        <ActivityIndicator color={theme.primary} />
      </View>
    );
  }

  return (
    <ScrollView contentContainerStyle={styles.container}>
      <Text style={styles.title}>Admin Settings</Text>

      <View style={styles.card}>
        <Text style={styles.sectionTitle}>Plan & Action Log Limit (N)</Text>
        <Text style={styles.text}>
          Plan: {account?.plan_name} ({account?.plan_code})
        </Text>
        <Text style={styles.text}>
          Effective last-N actions shown: {account?.effective_action_log_limit}
        </Text>
        {me?.user.is_super_admin && (
          <View style={styles.inlineRow}>
            <TextInput
              style={[styles.input, { flex: 1, marginBottom: 0 }]}
              placeholder="Override N (blank = plan default)"
              keyboardType="number-pad"
              value={overrideN}
              onChangeText={setOverrideN}
            />
            <Pressable style={styles.smallBtn} onPress={onSaveLimitOverride}>
              <Text style={styles.smallBtnText}>Save</Text>
            </Pressable>
          </View>
        )}
      </View>

      <View style={styles.card}>
        <Text style={styles.sectionTitle}>Team & Roles</Text>
        <TextInput
          style={styles.input}
          placeholder="member@company.com"
          autoCapitalize="none"
          keyboardType="email-address"
          value={inviteEmail}
          onChangeText={setInviteEmail}
        />
        <View style={styles.chips}>
          {ASSIGNABLE_ROLES.map((r) => (
            <Pressable
              key={r}
              onPress={() => setInviteRole(r)}
              style={[styles.chip, inviteRole === r && styles.chipActive]}
            >
              <Text style={[styles.chipText, inviteRole === r && styles.chipTextActive]}>{r}</Text>
            </Pressable>
          ))}
        </View>
        <Pressable style={styles.btn} onPress={onInvite}>
          <Text style={styles.btnText}>Add / Update Member</Text>
        </Pressable>

        {members.map((m) => (
          <View key={m.user_id} style={styles.rowItem}>
            <View style={{ flex: 1 }}>
              <Text style={styles.itemTitle}>{m.full_name}</Text>
              <Text style={styles.muted}>{m.email}</Text>
            </View>
            <Pressable
              onPress={() => {
                const idx = ASSIGNABLE_ROLES.indexOf(m.role);
                const next = ASSIGNABLE_ROLES[(idx + 1) % ASSIGNABLE_ROLES.length];
                onUpdateRole(m.user_id, next);
              }}
              style={styles.badge}
            >
              <Text style={styles.badgeText}>{m.role}</Text>
            </Pressable>
          </View>
        ))}
      </View>

      <View style={styles.card}>
        <Text style={styles.sectionTitle}>API Keys</Text>
        <View style={styles.inlineRow}>
          <TextInput
            style={[styles.input, { flex: 1, marginBottom: 0 }]}
            placeholder="Key name (e.g. Zapier)"
            value={newKeyName}
            onChangeText={setNewKeyName}
          />
          <Pressable style={styles.smallBtn} onPress={onCreateKey}>
            <Text style={styles.smallBtnText}>Create</Text>
          </Pressable>
        </View>

        {createdKey && (
          <View style={styles.secretBox}>
            <Text style={styles.secretLabel}>Copy now (shown once):</Text>
            <Text style={styles.secretVal} selectable>{createdKey}</Text>
            <Pressable
              onPress={async () => {
                await Clipboard.setStringAsync(createdKey);
                Alert.alert("Copied", "API key copied to clipboard.");
              }}
            >
              <Text style={styles.link}>Copy Key</Text>
            </Pressable>
          </View>
        )}

        {keys.map((k) => (
          <View key={k.id} style={styles.rowItem}>
            <View style={{ flex: 1 }}>
              <Text style={styles.itemTitle}>{k.name}</Text>
              <Text style={styles.muted}>
                {k.key_prefix}… {k.revoked_at ? "(revoked)" : ""}
              </Text>
            </View>
            {!k.revoked_at && (
              <Pressable onPress={() => onRevokeKey(k.id)}>
                <Text style={{ color: theme.danger, fontWeight: "600", fontSize: 13 }}>Revoke</Text>
              </Pressable>
            )}
          </View>
        ))}
      </View>
    </ScrollView>
  );
}

const styles = StyleSheet.create({
  container: { padding: 16, backgroundColor: theme.bg, flexGrow: 1 },
  center: { flex: 1, justifyContent: "center", alignItems: "center", backgroundColor: theme.bg },
  title: { fontSize: 24, fontWeight: "700", color: theme.text, marginBottom: 12 },
  card: {
    backgroundColor: theme.card,
    borderWidth: 1,
    borderColor: theme.border,
    borderRadius: theme.radius,
    padding: 14,
    marginBottom: 14,
  },
  sectionTitle: { fontSize: 16, fontWeight: "700", color: theme.text, marginBottom: 8 },
  text: { fontSize: 14, color: theme.text, marginBottom: 4 },
  muted: { fontSize: 12, color: theme.muted },
  itemTitle: { fontSize: 14, fontWeight: "600", color: theme.text },
  input: {
    backgroundColor: theme.bg,
    borderWidth: 1,
    borderColor: theme.border,
    borderRadius: 8,
    paddingHorizontal: 10,
    paddingVertical: 9,
    fontSize: 14,
    color: theme.text,
    marginBottom: 8,
  },
  inlineRow: { flexDirection: "row", gap: 8, alignItems: "center", marginTop: 8 },
  smallBtn: {
    backgroundColor: theme.primary,
    borderRadius: 8,
    paddingHorizontal: 14,
    paddingVertical: 10,
  },
  smallBtnText: { color: theme.primaryText, fontWeight: "600", fontSize: 13 },
  btn: {
    backgroundColor: theme.primary,
    borderRadius: 8,
    paddingVertical: 10,
    alignItems: "center",
    marginBottom: 10,
  },
  btnText: { color: theme.primaryText, fontWeight: "600", fontSize: 14 },
  chips: { flexDirection: "row", gap: 6, marginBottom: 10, flexWrap: "wrap" },
  chip: {
    paddingHorizontal: 10,
    paddingVertical: 5,
    borderRadius: 999,
    borderWidth: 1,
    borderColor: theme.border,
  },
  chipActive: { backgroundColor: theme.primary, borderColor: theme.primary },
  chipText: { fontSize: 12, color: theme.muted, fontWeight: "600" },
  chipTextActive: { color: theme.primaryText },
  rowItem: {
    flexDirection: "row",
    alignItems: "center",
    borderTopWidth: 1,
    borderTopColor: theme.border,
    paddingTop: 10,
    marginTop: 10,
  },
  badge: {
    backgroundColor: theme.badgeBg,
    paddingHorizontal: 10,
    paddingVertical: 4,
    borderRadius: 999,
  },
  badgeText: { fontSize: 11, fontWeight: "700", color: theme.badgeText, textTransform: "uppercase" },
  secretBox: {
    backgroundColor: "#FEF3C7",
    borderRadius: 8,
    padding: 10,
    marginTop: 10,
  },
  secretLabel: { fontSize: 12, fontWeight: "700", color: "#92400E" },
  secretVal: { fontSize: 12, fontFamily: "monospace", color: theme.text, marginVertical: 4 },
  link: { color: theme.primary, fontWeight: "600", fontSize: 13 },
});
