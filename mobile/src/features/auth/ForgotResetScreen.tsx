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

export function ForgotResetScreen() {
  const [step, setStep] = useState<"send" | "reset">("send");
  const [email, setEmail] = useState("");
  const [code, setCode] = useState("");
  const [newPassword, setNewPassword] = useState("");
  const [busy, setBusy] = useState(false);

  const onSend = async () => {
    const cleanEmail = email.trim().toLowerCase();
    if (!cleanEmail.includes("@")) {
      Alert.alert("Invalid email", "Enter your account email.");
      return;
    }
    setBusy(true);
    try {
      await apiRequest("/api/v1/auth/otp/send", {
        method: "POST",
        auth: false,
        body: { email: cleanEmail, purpose: "reset_password" },
      });
      setStep("reset");
    } catch (err) {
      Alert.alert("Error", err instanceof Error ? err.message : "Could not send code");
    } finally {
      setBusy(false);
    }
  };

  const onReset = async () => {
    if (code.trim().length !== 6 || newPassword.length < 8) {
      Alert.alert("Check details", "Enter 6-digit code and password (8+ chars).");
      return;
    }
    setBusy(true);
    try {
      await apiRequest("/api/v1/auth/password/reset", {
        method: "POST",
        auth: false,
        body: {
          email: email.trim().toLowerCase(),
          code: code.trim(),
          new_password: newPassword,
        },
      });
      Alert.alert("Password updated", "Sign in with your new password.");
      router.replace("/(auth)/login");
    } catch (err) {
      Alert.alert("Reset failed", err instanceof Error ? err.message : "Try again");
    } finally {
      setBusy(false);
    }
  };

  return (
    <ScrollView contentContainerStyle={styles.container} keyboardShouldPersistTaps="handled">
      <Text style={styles.title}>Reset Password</Text>
      <Text style={styles.subtitle}>
        {step === "send"
          ? "Request a 6-digit reset OTP via email."
          : "Enter the OTP code and choose a new password."}
      </Text>

      <TextInput
        style={styles.input}
        placeholder="you@company.com"
        placeholderTextColor={theme.muted}
        autoCapitalize="none"
        keyboardType="email-address"
        editable={step === "send"}
        value={email}
        onChangeText={setEmail}
      />

      {step === "reset" && (
        <>
          <TextInput
            style={styles.input}
            placeholder="6-digit OTP code"
            placeholderTextColor={theme.muted}
            keyboardType="number-pad"
            maxLength={6}
            value={code}
            onChangeText={setCode}
          />
          <TextInput
            style={styles.input}
            placeholder="New Password (8+ chars)"
            placeholderTextColor={theme.muted}
            secureTextEntry
            value={newPassword}
            onChangeText={setNewPassword}
          />
        </>
      )}

      <Pressable
        style={styles.button}
        onPress={step === "send" ? onSend : onReset}
        disabled={busy}
      >
        {busy ? (
          <ActivityIndicator color={theme.primaryText} />
        ) : (
          <Text style={styles.buttonText}>
            {step === "send" ? "Send Reset OTP" : "Update Password"}
          </Text>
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
  title: { fontSize: 24, fontWeight: "700", color: theme.text, marginBottom: 6 },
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
  },
  buttonText: { color: theme.primaryText, fontSize: 16, fontWeight: "600" },
  backBtn: { marginTop: 20, alignItems: "center" },
  link: { color: theme.primary, fontSize: 14, fontWeight: "600" },
});
