#pragma once
#include <SDL3/SDL.h>
#include <algorithm>
#include <cmath>

namespace iris_toolbar {
enum class Item { None, Handle, Surface, Ime, Fullscreen, Scale, Tools, Disconnect };

namespace detail {
constexpr float kPi = 3.14159265358979323846f;
constexpr int kSeg = 6, kN = 4 * (kSeg + 1);
inline void rrectPts(SDL_FPoint* out, float x, float y, float w, float h, float rad, float d) {
    float ex = x - d, ey = y - d, ew = w + 2.0f * d, eh = h + 2.0f * d;
    if (ew < 0.0f) {
        ex += ew * 0.5f;
        ew = 0.0f;
    }
    if (eh < 0.0f) {
        ey += eh * 0.5f;
        eh = 0.0f;
    }
    const float r = std::clamp(rad + d, 0.0f, std::min(ew, eh) * 0.5f);
    const float kx[4] = {ex + ew - r, ex + ew - r, ex + r, ex + r},
                ky[4] = {ey + r, ey + eh - r, ey + eh - r, ey + r};
    for (int c = 0, idx = 0; c < 4; ++c)
        for (int s = 0; s <= kSeg; ++s) {
            const float a = (float(c - 1) + float(s) / float(kSeg)) * (kPi * 0.5f);
            out[idx++] = {kx[c] + std::cos(a) * r, ky[c] + std::sin(a) * r};
        }
}
inline void fillPoly(SDL_Renderer* r, const SDL_FPoint* inP, const SDL_FPoint* outP, int n, float cx, float cy,
                     SDL_FColor col) {
    SDL_Vertex v[1 + 2 * kN];
    int idx[9 * kN], k = 0;
    const SDL_FColor z{col.r, col.g, col.b, 0.0f};
    v[0] = {{cx, cy}, col, {0.0f, 0.0f}};
    for (int i = 0; i < n; ++i) {
        v[1 + i] = {inP[i], col, {0.0f, 0.0f}};
        v[1 + n + i] = {outP[i], z, {0.0f, 0.0f}};
    }
    for (int i = 0; i < n; ++i) {
        const int j = (i + 1) % n, a = 1 + i, b = 1 + j, c = 1 + n + i, d = 1 + n + j;
        idx[k++] = 0;
        idx[k++] = a;
        idx[k++] = b;
        idx[k++] = a;
        idx[k++] = c;
        idx[k++] = b;
        idx[k++] = b;
        idx[k++] = c;
        idx[k++] = d;
    }
    SDL_RenderGeometry(r, nullptr, v, 1 + 2 * n, idx, k);
}
inline void fillRRect(SDL_Renderer* r, float x, float y, float w, float h, float rad, SDL_FColor col,
                      float aa = 1.0f) {
    SDL_FPoint inP[kN], outP[kN];
    rrectPts(inP, x, y, w, h, rad, -0.5f);
    rrectPts(outP, x, y, w, h, rad, aa - 0.5f);
    fillPoly(r, inP, outP, kN, x + w * 0.5f, y + h * 0.5f, col);
}
inline void fillCircle(SDL_Renderer* r, float cx, float cy, float rad, SDL_FColor col) {
    fillRRect(r, cx - rad, cy - rad, rad * 2.0f, rad * 2.0f, rad, col);
}
inline void drawRibbon(SDL_Renderer* r, const SDL_FPoint rings[4][kN], int n, bool closed, SDL_FColor col) {
    SDL_Vertex v[4 * kN];
    int idx[18 * kN], k = 0, segs = closed ? n : n - 1;
    const SDL_FColor c[4] = {{col.r, col.g, col.b, 0.0f}, col, col, {col.r, col.g, col.b, 0.0f}};
    for (int q = 0; q < 4; ++q)
        for (int i = 0; i < n; ++i) v[q * n + i] = {rings[q][i], c[q], {0.0f, 0.0f}};
    for (int q = 0; q < 3; ++q)
        for (int i = 0; i < segs; ++i) {
            const int j = (i + 1) % n, a = q * n + i, b = q * n + j, d0 = (q + 1) * n + i, d1 = (q + 1) * n + j;
            idx[k++] = a;
            idx[k++] = b;
            idx[k++] = d0;
            idx[k++] = b;
            idx[k++] = d1;
            idx[k++] = d0;
        }
    SDL_RenderGeometry(r, nullptr, v, 4 * n, idx, k);
}
inline void strokeRRect(SDL_Renderer* r, float x, float y, float w, float h, float rad, float thick,
                        SDL_FColor col) {
    if (thick < 1.0f) {
        col.a *= std::max(0.0f, thick);
        thick = 1.0f;
    }
    const float ht = thick * 0.5f - 0.5f, ds[4] = {-(ht + 1.0f), -ht, ht, ht + 1.0f};
    SDL_FPoint rings[4][kN];
    for (int q = 0; q < 4; ++q) rrectPts(rings[q], x, y, w, h, rad, ds[q]);
    drawRibbon(r, rings, kN, true, col);
}
inline void strokeArc(SDL_Renderer* r, float cx, float cy, float rad, float a0, float a1, float thick,
                      SDL_FColor col) {
    if (thick < 1.0f) {
        col.a *= std::max(0.0f, thick);
        thick = 1.0f;
    }
    const float ht = thick * 0.5f - 0.5f, ds[4] = {-(ht + 1.0f), -ht, ht, ht + 1.0f};
    constexpr int n = 24;
    SDL_FPoint rings[4][kN];
    for (int i = 0; i < n; ++i) {
        const float a = a0 + (a1 - a0) * (float(i) / float(n - 1)), ca = std::cos(a), sa = std::sin(a);
        for (int q = 0; q < 4; ++q) {
            const float rr = std::max(0.0f, rad + ds[q]);
            rings[q][i] = {cx + ca * rr, cy + sa * rr};
        }
    }
    drawRibbon(r, rings, n, false, col);
    fillCircle(r, cx + std::cos(a0) * rad, cy + std::sin(a0) * rad, thick * 0.5f, col);
    fillCircle(r, cx + std::cos(a1) * rad, cy + std::sin(a1) * rad, thick * 0.5f, col);
}
inline void capsuleLine(SDL_Renderer* r, float x0, float y0, float x1, float y1, float thick, SDL_FColor col) {
    if (thick < 1.0f) {
        col.a *= std::max(0.0f, thick);
        thick = 1.0f;
    }
    const float dx = x1 - x0, dy = y1 - y0, len = std::hypot(dx, dy);
    if (len < 1e-4f) {
        fillCircle(r, x0, y0, thick * 0.5f, col);
        return;
    }
    const float ux = dx / len, uy = dy / len, ri = thick * 0.5f - 0.5f, ro = thick * 0.5f + 0.5f;
    constexpr int m = 6;
    SDL_FPoint inP[kN], outP[kN];
    for (int s = 0; s <= m; ++s) {
        const float a = -kPi * 0.5f + kPi * (float(s) / float(m)), c = std::cos(a), sn = std::sin(a);
        const float nx = ux * c - uy * sn, ny = uy * c + ux * sn;
        inP[s] = {x1 + nx * ri, y1 + ny * ri};
        outP[s] = {x1 + nx * ro, y1 + ny * ro};
        inP[m + 1 + s] = {x0 - nx * ri, y0 - ny * ri};
        outP[m + 1 + s] = {x0 - nx * ro, y0 - ny * ro};
    }
    fillPoly(r, inP, outP, 2 * (m + 1), (x0 + x1) * 0.5f, (y0 + y1) * 0.5f, col);
}
} // namespace detail

struct Layout {
    float u = 0.0f, px = 0.0f, py = 0.0f, pw = 0.0f, ph = 0.0f, hx = 0.0f, hy = 0.0f, hw = 0.0f, hh = 0.0f,
          bx[5]{};
    Layout() = default;
    Layout(int width, int height, float scale) {
        if (width <= 0 || height <= 0) return;
        if (!(scale > 0.0f) || !std::isfinite(scale)) scale = 1.0f;
        u = std::min(scale, std::min(float(width) / 241.0f, float(height) / 76.0f));
        pw = 225.0f * u;
        ph = 48.0f * u;
        px = (float(width) - pw) * 0.5f;
        py = 12.0f * u;
        const float off[5] = {24.0f, 66.0f, 108.0f, 150.0f, 201.0f};
        for (int i = 0; i < 5; ++i) bx[i] = px + off[i] * u;
        hw = 58.0f * u;
        hh = 14.0f * u;
        hx = (float(width) - hw) * 0.5f;
        hy = 8.0f * u;
    }
    Item hit(float x, float y, bool expanded) const {
        if (u <= 0.0f || !std::isfinite(x) || !std::isfinite(y)) return Item::None;
        if (!expanded) {
            const float p = 14.0f * u;
            return (x >= hx - p && x <= hx + hw + p && y >= 0.0f && y <= hy + hh + p) ? Item::Handle
                                                                                      : Item::None;
        }
        const float r = ph * 0.5f, qx = std::clamp(x, px + r, px + pw - r), qy = py + r;
        if ((x - qx) * (x - qx) + (y - qy) * (y - qy) > r * r) return Item::None;
        const float hr2 = (20.5f * u) * (20.5f * u);
        constexpr Item items[5] = {Item::Ime, Item::Fullscreen, Item::Scale, Item::Tools, Item::Disconnect};
        for (int i = 0; i < 5; ++i)
            if ((x - bx[i]) * (x - bx[i]) + (y - qy) * (y - qy) <= hr2) return items[i];
        return Item::Surface;
    }
    void draw(SDL_Renderer* r, bool expanded, bool ime, bool fullscreen, bool pixel, bool confirm,
              Item hover) const {
        if (!r || u <= 0.0f) return;
        using namespace detail;
        float cr = 0.0f, cg = 0.0f, cb = 0.0f, ca = 0.0f;
        SDL_BlendMode bm = SDL_BLENDMODE_NONE;
        SDL_GetRenderDrawColorFloat(r, &cr, &cg, &cb, &ca);
        SDL_GetRenderDrawBlendMode(r, &bm);
        SDL_SetRenderDrawBlendMode(r, SDL_BLENDMODE_BLEND);
        if (!expanded) {
            const bool hov = hover == Item::Handle;
            const float hr = hh * 0.5f, gw = (hov ? 30.0f : 26.0f) * u, gh = 3.2f * u;
            fillRRect(r, hx + u, hy + 2.0f * u, hw - 2.0f * u, hh - 2.0f * u, hr - u, {0.0f, 0.0f, 0.0f, 0.32f},
                      5.0f * u);
            fillRRect(r, hx, hy, hw, hh, hr, {0.07f, 0.08f, 0.11f, hov ? 0.90f : 0.78f});
            strokeRRect(r, hx + 0.5f, hy + 0.5f, hw - 1.0f, hh - 1.0f, std::max(0.0f, hr - 0.5f), 1.0f,
                        {1.0f, 1.0f, 1.0f, hov ? 0.28f : 0.17f});
            fillRRect(r, hx + (hw - gw) * 0.5f, hy + (hh - gh) * 0.5f, gw, gh, gh * 0.5f,
                      hov ? SDL_FColor{0.58f, 0.84f, 1.0f, 1.0f} : SDL_FColor{0.92f, 0.94f, 0.98f, 0.84f});
        } else {
            const float cy = py + ph * 0.5f, pr = ph * 0.5f, br = 19.0f * u, sw = 1.75f * u,
                        dw = std::max(1.0f, u), dh = 22.0f * u;
            fillRRect(r, px + 1.5f * u, py + 3.0f * u, pw - 3.0f * u, ph - 3.0f * u, pr - 1.5f * u,
                      {0.0f, 0.0f, 0.0f, 0.34f}, 7.0f * u);
            fillRRect(r, px, py, pw, ph, pr, {0.07f, 0.08f, 0.11f, 0.84f});
            strokeRRect(r, px + 0.5f, py + 0.5f, pw - 1.0f, ph - 1.0f, std::max(0.0f, pr - 0.5f), 1.0f,
                        {1.0f, 1.0f, 1.0f, 0.16f});
            fillRRect(r, px + 175.5f * u - dw * 0.5f, cy - dh * 0.5f, dw, dh, dw * 0.5f,
                      {1.0f, 1.0f, 1.0f, 0.15f});
            const SDL_FColor ink{0.92f, 0.94f, 0.98f, 0.96f}, hi{1.0f, 1.0f, 1.0f, 1.0f},
                acc{0.52f, 0.80f, 1.0f, 1.0f};
            const bool act[4] = {ime, fullscreen, pixel, false};
            constexpr Item its[4] = {Item::Ime, Item::Fullscreen, Item::Scale, Item::Tools};
            SDL_FColor ic[4];
            for (int i = 0; i < 4; ++i) {
                const bool hov = hover == its[i];
                if (act[i] || hov)
                    fillCircle(r, bx[i], cy, br,
                               act[i] ? SDL_FColor{0.38f, 0.72f, 1.0f, hov ? 0.30f : 0.22f}
                                      : SDL_FColor{1.0f, 1.0f, 1.0f, 0.13f});
                ic[i] = act[i] ? acc : (hov ? hi : ink);
            }
            strokeRRect(r, bx[0] - 8.2f * u, cy - 5.6f * u, 16.4f * u, 11.2f * u, 2.2f * u, 1.55f * u, ic[0]);
            for (int row = 0; row < 2; ++row)
                for (int col = 0; col < 4; ++col)
                    fillRRect(r, bx[0] + (-5.45f + float(col) * 3.0f) * u, cy + (row ? -0.825f : -3.575f) * u,
                              1.9f * u, 1.65f * u, 0.45f * u, ic[0]);
            fillRRect(r, bx[0] - 3.9f * u, cy + 1.925f * u, 7.8f * u, 1.65f * u, 0.45f * u, ic[0]);
            const float fk = (fullscreen ? 2.8f : 7.0f) * u, ft = (fullscreen ? 7.0f : 2.8f) * u;
            for (int c = 0; c < 4; ++c) {
                const float sx = (c & 1) ? 1.0f : -1.0f, sy = (c & 2) ? 1.0f : -1.0f;
                capsuleLine(r, bx[1] + sx * fk, cy + sy * fk, bx[1] + sx * ft, cy + sy * fk, sw, ic[1]);
                capsuleLine(r, bx[1] + sx * fk, cy + sy * fk, bx[1] + sx * fk, cy + sy * ft, sw, ic[1]);
            }
            for (int c = 0; c < 4; ++c) {
                const float tx = bx[2] + ((c & 1) ? 1.2f : -7.6f) * u, ty = cy + ((c & 2) ? 1.2f : -7.6f) * u;
                if (pixel)
                    fillRRect(r, tx, ty, 6.4f * u, 6.4f * u, 1.15f * u, ic[2]);
                else
                    strokeRRect(r, tx + 0.8f * u, ty + 0.8f * u, 4.8f * u, 4.8f * u, 0.8f * u, 1.6f * u, ic[2]);
            }
            for (int c = 0; c < 4; ++c) {
                const float tx = bx[3] + ((c & 1) ? 1.5f : -7.1f) * u, ty = cy + ((c & 2) ? 1.5f : -7.1f) * u;
                fillRRect(r, tx, ty, 5.6f * u, 5.6f * u, 1.65f * u, ic[3]);
            }
            const bool dhov = hover == Item::Disconnect;
            if (confirm) {
                fillCircle(r, bx[4], cy, br,
                           dhov ? SDL_FColor{0.94f, 0.25f, 0.29f, 1.0f}
                                : SDL_FColor{0.85f, 0.19f, 0.23f, 0.96f});
                capsuleLine(r, bx[4] - 5.6f * u, cy + 0.3f * u, bx[4] - 1.5f * u, cy + 4.5f * u, 2.1f * u, hi);
                capsuleLine(r, bx[4] - 1.5f * u, cy + 4.5f * u, bx[4] + 6.0f * u, cy - 4.3f * u, 2.1f * u, hi);
            } else {
                fillCircle(r, bx[4], cy, br, {0.98f, 0.34f, 0.36f, dhov ? 0.25f : 0.11f});
                const SDL_FColor red =
                    dhov ? SDL_FColor{1.0f, 0.55f, 0.57f, 1.0f} : SDL_FColor{0.98f, 0.42f, 0.45f, 1.0f};
                strokeArc(r, bx[4], cy + 0.5f * u, 6.7f * u, -kPi * 0.5f + 0.64f, kPi * 1.5f - 0.64f, sw, red);
                capsuleLine(r, bx[4], cy - 7.6f * u, bx[4], cy - 0.9f * u, sw, red);
            }
        }
        SDL_SetRenderDrawColorFloat(r, cr, cg, cb, ca);
        SDL_SetRenderDrawBlendMode(r, bm);
    }
};
} // namespace iris_toolbar
