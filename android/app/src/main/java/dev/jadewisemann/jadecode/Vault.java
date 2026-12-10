package dev.jadewisemann.jadecode;

import android.security.keystore.KeyGenParameterSpec;
import android.security.keystore.KeyProperties;

import java.nio.ByteBuffer;
import java.security.InvalidKeyException;
import java.security.KeyStore;

import javax.crypto.AEADBadTagException;
import javax.crypto.Cipher;
import javax.crypto.KeyGenerator;
import javax.crypto.SecretKey;
import javax.crypto.spec.GCMParameterSpec;

/**
 * 기기 토큰을 Android Keystore의 AES 키로 봉인하고 연다.
 *
 * <p>키는 Keystore 밖으로 나오지 않는다(하드웨어가 있으면 그 안에 있다). 봉인한 값은
 * {@code IV(12바이트) || 암호문+태그}이고, Rust 쪽(jc-android)이 JNI로 부른다.
 * 앱을 지우면 키도 사라지므로 남은 파일은 열리지 않는다(그러면 다시 짝짓는다).
 *
 * <p>{@link #open}은 다시는 열 수 없는 값(키가 없거나 바뀜, 값이 깨짐)에 null을 주고, 저장소가
 * 잠깐 답하지 않는 고장은 예외로 알린다. Rust 쪽은 null이면 다시 짝짓고, 예외면 다시 시도하게 한다.
 */
public final class Vault {
    private static final String KEYSTORE = "AndroidKeyStore";
    private static final String ALIAS = "jadecode-device-token";
    private static final String CIPHER = "AES/GCM/NoPadding";
    private static final int IV_LEN = 12;
    private static final int TAG_BITS = 128;

    private Vault() {}

    /** 있는 키, 없으면 null. 여는 쪽은 새 키를 만들지 않는다. */
    private static SecretKey existingKey() throws Exception {
        KeyStore ks = KeyStore.getInstance(KEYSTORE);
        ks.load(null);
        KeyStore.Entry entry = ks.getEntry(ALIAS, null);
        if (entry instanceof KeyStore.SecretKeyEntry) {
            return ((KeyStore.SecretKeyEntry) entry).getSecretKey();
        }
        return null;
    }

    /** 봉인할 키: 없으면 만든다. */
    private static synchronized SecretKey key() throws Exception {
        SecretKey existing = existingKey();
        if (existing != null) {
            return existing;
        }
        KeyGenerator gen = KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, KEYSTORE);
        gen.init(new KeyGenParameterSpec.Builder(
                        ALIAS, KeyProperties.PURPOSE_ENCRYPT | KeyProperties.PURPOSE_DECRYPT)
                .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
                .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
                .setKeySize(256)
                .build());
        return gen.generateKey();
    }

    /** 평문을 봉인한다. IV는 Keystore가 정한다. */
    public static byte[] seal(byte[] plain) throws Exception {
        Cipher c = Cipher.getInstance(CIPHER);
        c.init(Cipher.ENCRYPT_MODE, key());
        byte[] iv = c.getIV();
        byte[] body = c.doFinal(plain);
        return ByteBuffer.allocate(iv.length + body.length).put(iv).put(body).array();
    }

    /**
     * {@link #seal}이 만든 값을 연다. 다시는 열 수 없으면(키가 없거나 바뀜, 값이 깨짐) null,
     * 저장소의 일시적인 고장(KeyStoreException, ProviderException 등)은 예외.
     */
    public static byte[] open(byte[] sealed) throws Exception {
        if (sealed.length <= IV_LEN) {
            return null;
        }
        SecretKey key = existingKey();
        if (key == null) {
            return null;
        }
        try {
            Cipher c = Cipher.getInstance(CIPHER);
            c.init(Cipher.DECRYPT_MODE, key, new GCMParameterSpec(TAG_BITS, sealed, 0, IV_LEN));
            return c.doFinal(sealed, IV_LEN, sealed.length - IV_LEN);
        } catch (AEADBadTagException | InvalidKeyException e) {
            // 다른 키로 봉인했거나 값이 바뀌었다. KeyPermanentlyInvalidatedException도 여기로 온다.
            return null;
        }
    }
}
