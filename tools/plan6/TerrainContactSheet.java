import java.awt.Color;
import java.awt.Font;
import java.awt.Graphics2D;
import java.awt.RenderingHints;
import java.awt.image.BufferedImage;
import java.io.IOException;
import java.nio.file.Path;
import javax.imageio.ImageIO;

/** Compares the same fixed aircraft view at each published detail level. */
class TerrainContactSheet {
    private record Scene(String name, String capture) {}

    private static final Scene[] SCENES = {
        new Scene("Arid mountains · seed 31742", "cascade-31742"),
        new Scene("Snowy mountains · seed 60821", "cascade-60821"),
        new Scene("Humid upland · seed 31742", "cascade-31742-upland"),
        new Scene("Broad lowland · seed 31742", "cascade-31742-lowland"),
        new Scene("Estuary · seed 31742", "cascade-31742-estuary"),
        new Scene("Inland lake · seed 31742", "cascade-31742-lake"),
        new Scene("High-latitude terrain after 1 Myr · seed 60821", "cascade-60821-polar"),
    };

    public static void main(String[] args) throws IOException {
        Path captures = Path.of(args[0]);
        String[] stages = {"fallback", "regional", "ready"};
        String[] labels = {"Coarse fallback", "Regional", "Aerial"};
        int width = 432;
        int height = 304;
        int gap = 12;
        int stride = height + 38;
        BufferedImage sheet = new BufferedImage(gap + (width + gap) * stages.length,
            50 + stride * SCENES.length, BufferedImage.TYPE_INT_RGB);
        Graphics2D graphics = sheet.createGraphics();
        graphics.setRenderingHint(RenderingHints.KEY_INTERPOLATION, RenderingHints.VALUE_INTERPOLATION_BICUBIC);
        graphics.setRenderingHint(RenderingHints.KEY_TEXT_ANTIALIASING, RenderingHints.VALUE_TEXT_ANTIALIAS_ON);
        graphics.setColor(new Color(27, 33, 39));
        graphics.fillRect(0, 0, sheet.getWidth(), sheet.getHeight());
        graphics.setColor(new Color(230, 235, 239));
        graphics.setFont(new Font(Font.SANS_SERIF, Font.BOLD, 19));
        for (int i = 0; i < stages.length; i++) graphics.drawString(labels[i], gap + i * (width + gap), 25);
        graphics.setFont(new Font(Font.SANS_SERIF, Font.PLAIN, 16));
        for (int row = 0; row < SCENES.length; row++) {
            Scene scene = SCENES[row];
            int y = 50 + row * stride;
            graphics.drawString(scene.name(), gap, y + 14);
            for (int column = 0; column < stages.length; column++) {
                Path source = captures.resolve(scene.capture() + "-" + stages[column] + ".png");
                BufferedImage frame = ImageIO.read(source.toFile());
                graphics.drawImage(frame, gap + column * (width + gap), y + 22, width, height, null);
            }
        }
        graphics.dispose();
        ImageIO.write(sheet, "png", captures.resolve("terrain-contact-sheet.png").toFile());
    }
}
