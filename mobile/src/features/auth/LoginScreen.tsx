import { router } from "expo-router";
import React, { useState } from "react";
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
import { apiRequest, type TokenPair } from "@/lib/api";
import { useAuth } from "@/lib/auth-context";
import { theme } from "@/lib/config";

export function LoginScreen() {
  const { setSession } = useAuth();
  const [mode, setMode] = useState<"password" | "otp">("password");
  const [email, setEmail] = useState("");
  const [password, setPassword] = useState("");
  const [busy, setBusy] = useState(false);

  const onSubmit = async () => {
    const cleanEmail = email.trim().toLowerCase();
    if (!cleanEmail.includes("@")) {
      Alert.alert("Invalid email", "Please enter a valid email address.");
      return;
    }
    setBusy(true);
    try {
      if (mode === "password") {
        const tokens = await apiRequest<TokenPair>("/api/v1/auth/login", {
          method: "POST",
          auth: false,
          body: { email: cleanEmail, password, device_name: "mobile" },
        });
        await setSession(tokens);
        router.replace("/(tabs)/leads");
      } else {
        await apiRequest("/api/v1/auth/otp/send", {
          method: "POST",
          auth: false,
          body: { email: cleanEmail, purpose: "login_otp" },
        });
        router.push({
          pathname: "/(auth)/verify-otp",
          params: { email: cleanEmail, purpose: "login_otp" },
        });
      }
    } catch (err) {
      Alert.alert("Sign in failed", err instanceof Error ? err.message : "Try again");
    } finally {
      setBusy(false);
    }
  };

  return (
    <ScrollView contentContainerStyle={styles.container} keyboardShouldPersistTaps="handled">
      <Text style={styles.title}>Lead Platform</Text>
      <Text style={styles.subtitle}>Sign in to manage high-volume leads</Text>

      <View style={styles.tabs}>
        <Pressable
          style={[styles.tab, mode === "password" && styles.tabActive]}
          onPress={() => setMode("password")}
        >
          <Text style={[styles.tabText, mode === "password" && styles.tabTextActive]}>Password</Text>
        </Pressable>
        <Pressable
          style={[styles.tab, mode === "otp" && styles.tabActive]}
          onPress={() => setMode("otp")}
        >
          <Text style={[styles.tabText, mode === "otp" && styles.tabTextActive]}>Email OTP</Text>
        </Pressable>
      </View>

      <TextInput
        style={styles.input}
        placeholder="you@company.com"
        placeholderTextColor={theme.muted}
        autoCapitalize="none"
        keyboardType="email-address"
        value={email}
        onChangeText={setEmail}
      />

      {mode === "password" && (
        <TextInput
          style={styles.input}
          placeholder="Password"
          placeholderTextColor={theme.muted}
          secureTextEntry
          value={password}
          onChangeText={setPassword}
        />
      )}

      <Pressable style={styles.button} onPress={onSubmit} disabled={busy}>
        {busy ? (
          <ActivityIndicator color={theme.primaryText} />
        ) : (
          <Text style={styles.buttonText}>
            {mode === "password" ? "Sign In" : "Send 6-Digit OTP"}
          </Text>
        )}
      </Pressable>

      <View style={styles.links}>
        <Pressable onPress={() => router.push("/(auth)/register")}>
          <Text style={styles.link}>Create account</Text>
        </Pressable>
        <Pressable onPress={() => router.push("/(auth)/forgot")}>
          <Text style={styles.link}>Forgot password?</Text>
        </Pressable>
      </View>
    </ScrollView>
  );
}

const styles = StyleSheet.create({
  container: { flexGrow: 1, justifyContent: "center", padding: 24, backgroundColor: theme.bg },
  title: { fontSize: 28, fontWeight: "700", color: theme.text, marginBottom: 6 },
  subtitle: { fontSize: 15, color: theme.muted, marginBottom: 24 },
  tabs: {
    flexDirection: "row",
    backgroundColor: theme.border,
    borderRadius: theme.radius,
    padding: 4,
    marginBottom: 16,
  },
  tab: { flex: 1, paddingVertical: 10, alignItems: "center", borderRadius: 8 },
  tabActive: { backgroundColor: theme.card },
  tabText: { fontSize: 14, fontWeight: "600", color: theme.muted },
  tabTextActive: { color: theme.text },
  input: {
    backgroundColor: theme.card,
    borderWidth: 1,
    borderColor: theme.border,
    borderRadius: theme.radius,
    paddingHorizontal: 14,
    paddingVertical: 12,
    fontSize: 15,
    color: theme.text,
    marginBottom: 12,
  },
  button: {
    backgroundColor: theme.primary,
    borderRadius: theme.radius,
    paddingVertical: 14,
    alignItems: "center",
    marginTop: 4,
  },
  buttonText: { color: theme.primaryText, fontSize: 16, fontWeight: "600" },
  links: { flexDirection: "row", justifyContent: "space-between", marginTop: 20 },
  link: { color: theme.primary, fontSize: 14, fontWeight: "600" },
});
