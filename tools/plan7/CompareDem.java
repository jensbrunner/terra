import java.awt.*;
import java.awt.image.BufferedImage;
import java.awt.image.Raster;
import java.io.*;
import java.nio.file.*;
import java.util.Arrays;
import javax.imageio.ImageIO;

/**
 * Compare a 64 km Terra terrain survey with a Copernicus/WorldDEM crop.
 *
 * <p>Usage:
 * <pre>
 * java CompareDem.java &lt;dem-image&gt; &lt;terrain.csv&gt; &lt;output.png&gt;
 * </pre>
 *
 * <p>{@code <terrain.csv>} is the 257 × 257 {@code <name>.csv} written by
 * {@code terra-cli terrain} (comment header plus rows); {@code <dem-image>} is
 * any image {@link javax.imageio.ImageIO} can read covering the same 64 km
 * Alpine crop. The output is a side-by-side hillshade PNG with attribution.
 *
 * <p>Standard output: one {@code Relief ... m, slope p50 ..., p90 ...} line per
 * grid (real DEM and synthetic). The real DEM is resampled bilinearly to
 * 257 × 257 assuming 111.2 km per degree and a 46.5°N longitude scale.
 *
 * <p>Evaluation-only: this is a visual side-by-side, not a correctness gate. It
 * does not score the match, writes no metrics file and is not part of CI. No
 * Earth data is baked into a Terra world, and DEM/crop inputs are not checked
 * in. Run from {@code tools/plan7} with a JDK that supports single-file source
 * launch.
 */
public class CompareDem {
    private static final int SIZE = 257;
    private static final double SPACING = 250;

    public static void main(String[] args) throws IOException {
        var dem = ImageIO.read(new File(args[0])).getRaster();
        var terrain = Files.readAllLines(Path.of(args[1]));
        var real = new double[SIZE][SIZE];
        var synthetic = new double[SIZE][SIZE];
        for (int y = 0; y < SIZE; y++) {
            var row = terrain.get(y + 1).split(",");
            for (int x = 0; x < SIZE; x++) {
                double east = (x - (SIZE - 1) * 0.5) * SPACING;
                double south = (y - (SIZE - 1) * 0.5) * SPACING;
                double demX = dem.getWidth() * (0.5 + east / (111_200 * Math.cos(Math.toRadians(46.5))));
                double demY = dem.getHeight() * (0.5 + south / 111_200);
                real[y][x] = height(dem, demX, demY);
                synthetic[y][x] = Double.parseDouble(row[x]);
            }
        }
        var figure = new BufferedImage(2 * SIZE + 21, SIZE + 85, BufferedImage.TYPE_INT_RGB);
        var graphics = figure.createGraphics();
        graphics.setColor(new Color(246, 244, 238));
        graphics.fillRect(0, 0, figure.getWidth(), figure.getHeight());
        graphics.setColor(Color.BLACK);
        graphics.setFont(new Font(Font.SANS_SERIF, Font.BOLD, 13));
        graphics.drawString("Swiss Alps · Copernicus DEM", 7, 21);
        graphics.drawString("Terra · Reconstructed mountain", SIZE + 14, 21);
        graphics.drawImage(shade(real), 7, 29, null);
        graphics.drawImage(shade(synthetic), SIZE + 14, 29, null);
        graphics.setFont(new Font(Font.SANS_SERIF, Font.PLAIN, 10));
        graphics.drawString("64 km square · 250 m sample spacing · same illumination", 7, SIZE + 43);
        graphics.drawString("Copernicus WorldDEM-30 © DLR e.V. 2010–2014 and © Airbus Defence and Space GmbH 2014–2018", 7, SIZE + 59);
        graphics.drawString("Provided under Copernicus by the European Union and ESA, all rights reserved.", 7, SIZE + 73);
        graphics.dispose();
        ImageIO.write(figure, "png", new File(args[2]));
    }

    private static double height(Raster source, double x, double y) {
        int ix = (int)x;
        int iy = (int)y;
        double dx = x - ix;
        double dy = y - iy;
        double a = source.getSampleDouble(ix, iy, 0) * (1-dx) + source.getSampleDouble(ix+1, iy, 0) * dx;
        double b = source.getSampleDouble(ix, iy+1, 0) * (1-dx) + source.getSampleDouble(ix+1, iy+1, 0) * dx;
        return a * (1-dy) + b * dy;
    }

    private static BufferedImage shade(double[][] grid) {
        var slopes = new double[SIZE * SIZE];
        double min = Double.POSITIVE_INFINITY;
        double max = Double.NEGATIVE_INFINITY;
        var image = new BufferedImage(SIZE, SIZE, BufferedImage.TYPE_INT_RGB);
        for (int y = 0; y < SIZE; y++) for (int x = 0; x < SIZE; x++) {
            int l = Math.max(0, x-1), r = Math.min(SIZE-1, x+1);
            int t = Math.max(0, y-1), b = Math.min(SIZE-1, y+1);
            double dx = (grid[y][r] - grid[y][l]) / ((r-l) * SPACING);
            double dy = (grid[t][x] - grid[b][x]) / ((b-t) * SPACING);
            double light = (0.5*dx - 0.5*dy + 0.6) / Math.sqrt((dx*dx + dy*dy + 1) * 0.86);
            int gray = (int)(255 * Math.pow(0.18 + 0.82*Math.max(0, light), 0.85));
            image.setRGB(x, y, (gray << 16) | (gray << 8) | gray);
            slopes[y*SIZE+x] = Math.toDegrees(Math.atan(Math.hypot(dx, dy)));
            min = Math.min(min, grid[y][x]);
            max = Math.max(max, grid[y][x]);
        }
        Arrays.sort(slopes);
        System.out.printf("Relief %.1f m, slope p50 %.2f°, p90 %.2f°%n", max-min, slopes[slopes.length/2], slopes[slopes.length*9/10]);
        return image;
    }
}
