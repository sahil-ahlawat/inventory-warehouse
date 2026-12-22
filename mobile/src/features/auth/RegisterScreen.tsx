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
} from "react-native";
import { apiRequest } from "@/lib/api";
import { theme } from "@/lib/config";

export function RegisterScreen() {
  const [fullName, setFullName] = useState("");
  const [accountName, setAccountName] = useState("");
  const [email, setEmail] = useState("");
  const [password, setPassword] = useState("");
  const [busy, setBusy] = useState(false);

  const onSubmit = async () => {
    const cleanEmail = email.trim().toLowerCase();
    if (!fullName.trim() || !cleanEmail.includes("@") || password.length < 8) {
      Alert.alert("Check details", "Enter name, valid email, and password (8+ chars).");
      return;
    }
    setBusy(true);
    try {
      await apiRequest("/api/v1/auth/register", {
        method: "POST",
        auth: false,
        body: {
          full_name: fullName.trim(),
          account_name: accountName.trim() || undefined,
          email: cleanEmail,
          password,
        },
      });
      router.replace({
        pathname: "/(auth)/verify-otp",
        params: { email: cleanEmail, purpose: "verify_email" },
      });
    } catch (err) {
      Alert.alert("Registration failed", err instanceof Error ? err.message : "Try again");
    } finally {
      setBusy(false);
    }
  };

  return (
    <ScrollView contentContainerStyle={styles.container} keyboardShouldPersistTaps="handled">
      <Text style={styles.title}>Create Account</Text>
      <Text style={styles.subtitle}>We will email you a 6-digit verification code.</Text>

      <TextInput
        style={styles.input}
        placeholder="Full Name"
        placeholderTextColor={theme.muted}
        value={fullName}
        onChangeText={setFullName}
      />
      <TextInput
        style={styles.input}
        placeholder="Workspace / Company Name (optional)"
        placeholderTextColor={theme.muted}
        value={accountName}
        onChangeText={setAccountName}
      />
      <TextInput
        style={styles.input}
        placeholder="Work Email"
        placeholderTextColor={theme.muted}
        autoCapitalize="none"
        keyboardType="email-address"
        value={email}
        onChangeText={setEmail}
      />
      <TextInput
        style={styles.input}
        placeholder="Password (min 8 chars)"
        placeholderTextColor={theme.muted}
        secureTextEntry
        value={password}
        onChangeText={setPassword}
      />

      <Pressable style={styles.button} onPress={onSubmit} disabled={busy}>
        {busy ? (
          <ActivityIndicator color={theme.primaryText} />
        ) : (
          <Text style={styles.buttonText}>Create & Send OTP</Text>
        )}
      </Pressable>

      <Pressable onPress={() => router.back()} style={styles.backBtn}>
        <Text style={styles.link}>Back to Sign In</Text>
      </Pressable>
    </ScrollView>
  );
}

const styles = StyleSheet.create({
  container: { flexGrow: 1, justifyContent: "center", padding: 24, backgroundColor: theme.bg },
  title: { fontSize: 26, fontWeight: "700", color: theme.text, marginBottom: 6 },
  subtitle: { fontSize: 14, color: theme.muted, marginBottom: 20 },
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
  backBtn: { marginTop: 20, alignItems: "center" },
  link: { color: theme.primary, fontSize: 14, fontWeight: "600" },
});
