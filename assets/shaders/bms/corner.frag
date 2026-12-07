void main() {
    gl_FragColor = texture2D(tex, v_coords) * (cornerCoverage() * alpha);
}
