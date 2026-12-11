import Foundation

// Same perspective model and season-3 calibration as overlay/win32/src/camera.rs.
// Arknights-Tile-Pos is MIT licensed; attribution remains in THIRD-PARTY-NOTICES.txt.
struct OverlayCamera {
    let size: CGSize
    let position: (Double, Double, Double)

    init?(placement: OverlayPlacement, size: CGSize) {
        guard placement.valid, placement.level.lowercased().hasPrefix("activities/act3autochess/"),
              placement.width == 55, placement.height == 36, !placement.units.isEmpty,
              size.height > 0, size.width * 9 >= size.height * 16 else { return nil }
        if placement.units.allSatisfy({ (28...35).contains($0.row) }) {
            position = (-22.400, -19.175, -9.489)
        } else if placement.units.allSatisfy({ (13...20).contains($0.row) }) {
            position = (-16.974, -5.555, -12.178)
        } else { return nil }
        self.size = size
    }

    func spot(_ unit: OverlayUnit) -> (point: CGPoint, tile: Double) {
        let x = Double(unit.col) - 27, y = 17.5 - Double(unit.row), z = Double(unit.height) * -0.4
        let left = project(x - 0.5, y, z), right = project(x + 0.5, y, z)
        return (project(x, y, z), right.x - left.x)
    }

    private func project(_ x: Double, _ y: Double, _ z: Double) -> CGPoint {
        let dx = x - position.0, dy = y - position.1, dz = z - position.2
        let tilt = Double.pi / 6, focal = 1 / tan(Double.pi / 9)
        let viewY = cos(tilt) * dy - sin(tilt) * dz
        let depth = sin(tilt) * dy + cos(tilt) * dz
        return CGPoint(x: (1 + focal * size.height / size.width * dx / depth) / 2 * size.width,
                       y: (1 - focal * viewY / depth) / 2 * size.height)
    }
}
