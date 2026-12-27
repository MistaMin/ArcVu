#pragma once
#include <JuceHeader.h>
#include "PluginProcessor.h"
#include "ParameterPanel.h"

class ArcVuEditor : public juce::AudioProcessorEditor, private juce::Timer {
public:
    explicit ArcVuEditor(ArcVuProcessor&);
    void paint(juce::Graphics&) override;
    void paintOverChildren(juce::Graphics&) override;
    void resized() override;
    void showPanel(int group);
    ArcVuParameterPanel* parameterPanel() { return controls.get(); }
    void mouseDown(const juce::MouseEvent&) override;
    void mouseDrag(const juce::MouseEvent&) override;
    void mouseUp(const juce::MouseEvent&) override;

private:
    std::vector<ArcVuPaint> paintCmds = std::vector<ArcVuPaint>(8192);  // reused every repaint
    std::vector<ArcVuPaint> nextPaintCmds = std::vector<ArcVuPaint>(8192);
    struct SceneState {
        uint64_t version = 0;
        int width = 0, height = 0;
        float viewWidth = 0.0f, viewHeight = 0.0f;
        int face = -1, panel = -1, controlPanel = 0, skin = -1, theme = -1;
        int presetCategory = -1, dragMode = -1, slowMode = -1;
        unsigned char label[32] {};
    } paintState;
    int paintCmdCount = 0;
    bool hasPaintScene = false;
    bool needsFullRepaint = false;
    bool askedForAll = false;
    juce::Image paintImage;
    float paintOverlayScale = 1.0f;
    bool paintOverlay = false;
    bool buildingOverlay = false;
    bool refreshScene(bool fromPaint);
    void drawScene(juce::Graphics&);
    bool isChildRepaint(juce::Rectangle<int> clip);
    void timerCallback() override;
    ArcVuProcessor& arcvu;
    int dragTrim = -1;
    float dragOrigin = 0.0f;
    int lastHz = 30;
    int lastFace = -1;
    int lastStep = -1;
    int lastSkin = 0;
    float lastExtra = 0.0f;
    float userScale = 1.0f;
    bool zoomDirty = false;
    juce::ComponentBoundsConstrainer constrainer;
    juce::TextEditor labelBox;
    void commitLabel();
    void choosePresetFile(bool save);
    bool runPresetRow(int row);
    void showUserPresetMenu();
    std::unique_ptr<juce::FileChooser> presetChooser;
    std::unique_ptr<ArcVuParameterPanel> controls;
    juce::TooltipWindow tooltip { this, 700 };
};
