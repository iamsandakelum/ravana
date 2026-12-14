
#define ROOT "UAV(u0)"
RWByteAddressBuffer tally : register(u0);
[RootSignature(ROOT)]
[numthreads(64, 1, 1)]
void main(uint3 thread : SV_DispatchThreadID)
{
    uint number = thread.x;
    [loop] for (uint step = 0; step < 400000u; step++)
    {
        number = number * 1664525u + 1013904223u;
    }
    tally.Store(thread.x * 4u, number);
}
