// Настройка картинки и перевод HDR в обычный диапазон. После правки собрать заново:
//   fxc /T vs_4_0 /E vs /O3 /Qstrip_reflect /Qstrip_debug /Fo src/look_vs.cso src/look.hlsl
//   fxc /T ps_4_0 /E ps /O3 /Qstrip_reflect /Qstrip_debug /Fo src/look_ps.cso src/look.hlsl
Texture2D pic : register(t0);
SamplerState near : register(s0);
cbuffer Look : register(b0) {
    float bright, contrast, satur, gamma;
    // Шаг до соседней точки; kind: 0 обычное видео, 1 HDR10 (PQ), 2 HLG, 3 обычная яркость с цветами BT.2020; для экрана с HDR 4 HDR10 как есть, 5 из HLG в PQ; peak: яркость записи в нитах.
    float2 texel; float sharp, kind;
    float peak; float3 none;
};
// Белый обычной сцены в HDR по BT.2408.
static const float WHITE = 203;

struct V { float4 pos : SV_Position; float2 uv : TEXCOORD; };
V vs(uint n : SV_VertexID) {
    V v;
    v.uv = float2((n << 1) & 2, n & 2);
    v.pos = float4(v.uv * float2(2, -2) + float2(-1, 1), 0, 1);
    return v;
}

float3 from_pq(float3 x) {
    float3 p = pow(max(x, 0), 1 / 78.84375);
    return 10000 * pow(max(p - 0.8359375, 0) / (18.8515625 - 18.6875 * p), 1 / 0.1593017578125);
}
float to_pq(float x) {
    float p = pow(max(x, 0) / 10000, 0.1593017578125);
    return pow((0.8359375 + 18.8515625 * p) / (1 + 18.6875 * p), 78.84375);
}
// Сжатие ярких мест по BT.2390: тёмное и среднее не меняются.
float squeeze(float nits) {
    float top = to_pq(peak), lim = to_pq(WHITE) / top, knee = max(1.5 * lim - 0.5, 0);
    float e = min(to_pq(nits) / top, 1);
    if (lim < 1 && e > knee) {
        float t = (e - knee) / (1 - knee), t2 = t * t, t3 = t2 * t;
        e = (2 * t3 - 3 * t2 + 1) * knee + (t3 - 2 * t2 + t) * (1 - knee) + (3 * t2 - 2 * t3) * lim;
    }
    return from_pq((e * top).xxx).x;
}
float3 hlg(float3 c) {
    c = c <= 0.5 ? c * c / 3 : (exp((c - 0.55991073) / 0.17883277) + 0.28466892) / 12;
    return c * peak * pow(max(dot(c, float3(0.2627, 0.6780, 0.0593)), 1e-6), 0.2);
}
float3 to_sdr(float3 c) {
    if (kind < 1.5) {
        c = from_pq(c);
    } else if (kind > 2.5) {
        c = pow(max(c, 0), 2.2);
    } else {
        c = hlg(c);
    }
    if (kind < 2.5) {
        float m = max(max(c.r, c.g), max(c.b, 1e-4));
        c *= squeeze(m) / m / WHITE;
    }
    // BT.2020 -> BT.709; чего обычный экран не покажет, то бледнеет, а не обрезается.
    c = float3(dot(c, float3(1.660491, -0.587641, -0.072850)), dot(c, float3(-0.124550, 1.132900, -0.008349)), dot(c, float3(-0.018151, -0.100579, 1.118730)));
    float l = max(dot(c, float3(0.2126, 0.7152, 0.0722)), 0), lo = min(c.r, min(c.g, c.b)), hi = max(c.r, max(c.g, c.b));
    if (lo < 0) c = l + (c - l) * (l / max(l - lo, 1e-6));
    hi = max(c.r, max(c.g, c.b));
    if (hi > 1) c = l < 1 ? l + (c - l) * ((1 - l) / max(hi - l, 1e-6)) : 1;
    return pow(saturate(c), 1 / 2.2);
}

float4 ps(V v) : SV_Target {
    float3 c = pic.Sample(near, v.uv).rgb;
    if (sharp != 0) {
        float3 s = pic.Sample(near, v.uv + float2(texel.x, 0)).rgb + pic.Sample(near, v.uv - float2(texel.x, 0)).rgb
                 + pic.Sample(near, v.uv + float2(0, texel.y)).rgb + pic.Sample(near, v.uv - float2(0, texel.y)).rgb;
        c = saturate(c + (c - s / 4) * sharp);
    }
    if (kind > 4.5) {
        c = hlg(c);
        c = float3(to_pq(c.r), to_pq(c.g), to_pq(c.b));
    } else if (kind > 0.5 && kind < 3.5) {
        c = to_sdr(c);
    }
    c = (c - 0.5) * contrast + 0.5 + bright;
    float l = dot(c, float3(0.2126, 0.7152, 0.0722));
    c = pow(saturate(l + (c - l) * satur), gamma);
    // Лёгкий шум прячет ступеньки на плавных переходах.
    c += (frac(52.9829189 * frac(dot(v.pos.xy, float2(0.06711056, 0.00583715)))) - 0.5) / (kind > 3.5 ? 1023 : 255);
    return float4(c, 1);
}
