// Качественное изменение размера в два прохода: сначала по ширине, потом по высоте. После правки собрать заново:
//   fxc /T ps_4_0 /E ps /O3 /Qstrip_reflect /Qstrip_debug /Fo src/fit_ps.cso src/fit.hlsl
Texture2D pic : register(t0);
// Строка на каждую новую точку: номер первой старой точки, затем веса. Считает их look.rs.
Texture2D<float> table : register(t1);
cbuffer Fit : register(b0) {
    // Полный размер источника и нового вдоль этого прохода, 1: по высоте; сколько весов в строке.
    float from, to, tall, taps;
};

float4 ps(float4 pos : SV_Position) : SV_Target {
    int2 at = (int2)pos.xy;
    int line_ = tall > 0.5 ? at.y : at.x, top = (int)from - 1, n = (int)taps;
    float wide = max(from / to, 1), a = table.Load(int3(0, line_, 0));
    // Две ближайшие точки: то, что светлее и темнее них, вдвое ослабляем: каёмки почти не видны, а детали целы.
    float mid = (line_ + 0.5) * from / to - 0.5 - a;
    float3 sum = 0, lo = 1, hi = 0;
    [loop] for (int i = 0; i < n; i++) {
        int k = clamp((int)a + i, 0, top);
        float3 v = pic.Load(tall > 0.5 ? int3(at.x, k, 0) : int3(k, at.y, 0)).rgb;
        sum += v * table.Load(int3(i + 1, line_, 0));
        if (abs(i - mid) < wide) {
            lo = min(lo, v);
            hi = max(hi, v);
        }
    }
    return float4(lerp(sum, clamp(sum, lo, hi), 0.5), 1);
}
